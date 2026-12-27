//! Draws the picture behind a window. There are only plain shapes here; what they add up to is up
//! to the formulas in the theme.

use egui::Color32;

use super::formula::{Formula, Scope, I, N, P};
use super::{Fill, Look, Tint};
use crate::raster::{blend, dim, pack};

/// A part of the window with layers of its own.
#[derive(Debug)]
pub(super) struct Sheet {
    /// Left, top, width and height as shares of the window.
    pub area: [f32; 4],
    pub margin: f32,
    pub layers: Vec<Layer>,
}

#[derive(Debug)]
pub(super) struct Layer {
    pub shape: Shape,
    pub when: Formula,
    pub alpha: Formula,
    pub shade: Formula,
    pub colors: Vec<Tint>,
    pub add: bool,
}

#[derive(Debug)]
pub(super) enum Shape {
    /// Everything between two curves.
    Area { y: Formula, to: Formula, fade: Formula },
    Line { count: Formula, x: Formula, y: Formula, width: Formula, glow: Formula, closed: bool },
    /// Dots, or short strokes if they have a second end.
    Dots { count: Formula, x: Formula, y: Formula, end: Option<[Formula; 2]>, size: Formula, glow: Formula },
    Bars { count: Formula, x: Formula, y: Formula, width: Formula, height: Formula },
}

const MOST: f32 = 2000.0;

type Shades = [u32; 256];

impl Look {
    /// The picture for a window of this many pixels. `below` makes it solid, for windows that
    /// nothing can show through.
    pub fn paint(&self, is_dark: bool, (width, height): (u32, u32), scale: f32, paper: Color32, below: Option<Color32>) -> Vec<u32> {
        let mut out = vec![pack(below.unwrap_or_default()); width as usize * height as usize];
        let (w, h) = (width as f32, height as f32);
        match self.fill("window", is_dark) {
            Some(Fill::Gradient { angle, stops }) => gradient(&mut out, w, h, *angle, stops),
            Some(Fill::Plain(color)) => out.iter_mut().for_each(|pixel| blend(pixel, pack(*color))),
            None => out.fill(pack(paper)),
        }
        // No time passes here, and there is no music: those names are 0.
        let own = [0.0, 0.0, 0.0, 1.0, w / scale, h / scale];
        let mut canvas = Canvas {
            out: &mut out,
            mask: Vec::new(),
            wide: width as i32,
            clip: [0; 4],
            scale,
            w,
            h,
            scope: Scope { own, signals: vec![0.0; self.signals], bands: Vec::new() },
        };
        for sheet in &self.sheets {
            let span = |from: f32, share: f32, of: f32| {
                let start = from * of - sheet.margin * scale;
                let end = (from + share) * of + sheet.margin * scale;
                (start.round().clamp(0.0, of) as i32, end.round().clamp(0.0, of) as i32)
            };
            let [x, y, share_w, share_h] = sheet.area;
            let ((x0, x1), (y0, y1)) = (span(x, share_w, w), span(y, share_h, h));
            canvas.clip = [x0, y0, x1, y1];
            for layer in &sheet.layers {
                if layer.when.at(&canvas.scope) > 0.0 {
                    canvas.layer(layer, &self.shades(&layer.colors, is_dark));
                }
            }
        }
        out
    }

    /// 256 steps from the first color to the last.
    fn shades(&self, colors: &[Tint], is_dark: bool) -> Shades {
        let all: Vec<Color32> = colors
            .iter()
            .map(|tint| match tint {
                Tint::Fixed(color) => *color,
                Tint::Named(name) => self.color(name, is_dark).unwrap_or(Color32::GRAY),
            })
            .collect();
        let last = all.len() - 1;
        std::array::from_fn(|i| {
            let at = i as f32 / 255.0 * last as f32;
            pack(all[at as usize].lerp_to_gamma(all[(at as usize + 1).min(last)], at.fract()))
        })
    }
}

fn gradient(out: &mut [u32], w: f32, h: f32, angle: Option<f32>, stops: &[(f32, Color32)]) {
    let shade = |at: f32| {
        let after = stops.iter().position(|stop| stop.0 >= at).unwrap_or(stops.len() - 1);
        let (a, b) = (stops[after.saturating_sub(1)], stops[after]);
        let share = if b.0 > a.0 { ((at - a.0) / (b.0 - a.0)).clamp(0.0, 1.0) } else { 1.0 };
        pack(a.1.lerp_to_gamma(b.1, share))
    };
    let steps: Vec<u32> = (0..1024).map(|i| shade(i as f32 / 1023.0)).collect();
    // The same directions as in CSS.
    let (sin, cos) = angle.unwrap_or(0.0).to_radians().sin_cos();
    let long = (w * sin).abs() + (h * cos).abs();
    let far = w.hypot(h) / 2.0;
    for (y, row) in out.chunks_mut(w as usize).enumerate() {
        let dy = y as f32 + 0.5 - h / 2.0;
        for (x, pixel) in row.iter_mut().enumerate() {
            let dx = x as f32 + 0.5 - w / 2.0;
            let at = if angle.is_some() { (dx * sin - dy * cos) / long + 0.5 } else { dx.hypot(dy) / far };
            blend(pixel, steps[(at.clamp(0.0, 1.0) * 1023.0) as usize]);
        }
    }
}

struct Canvas<'a> {
    out: &'a mut [u32],
    /// Strength and shade of every pixel of a layer made of strokes.
    mask: Vec<(u8, u8)>,
    wide: i32,
    /// Left, top, right and bottom of what may be drawn on.
    clip: [i32; 4],
    scale: f32,
    /// The size of the window in pixels.
    w: f32,
    h: f32,
    scope: Scope,
}

/// Adding looks like light.
fn put(pixel: &mut u32, color: u32, strength: u32, add: bool) {
    let color = dim(color, strength);
    if !add {
        return blend(pixel, color);
    }
    let (old, new) = (pixel.to_be_bytes(), color.to_be_bytes());
    *pixel = u32::from_be_bytes(std::array::from_fn(|i| old[i].saturating_add(new[i])));
}

impl Canvas<'_> {
    /// Works formulas out for one of `n` points.
    fn point(&mut self, i: usize, n: usize) {
        self.scope.own[I] = i as f32;
        self.scope.own[N] = n as f32;
        self.scope.own[P] = if n > 1 { i as f32 / (n - 1) as f32 } else { 0.0 };
    }

    fn get(&self, formula: &Formula) -> f32 {
        formula.at(&self.scope)
    }

    fn strength(&self, formula: &Formula) -> f32 {
        self.get(formula).clamp(0.0, 1.0) * 255.0
    }

    fn shade(&self, layer: &Layer) -> u8 {
        (self.get(&layer.shade).clamp(0.0, 1.0) * 255.0) as u8
    }

    fn count(&self, formula: &Formula) -> usize {
        self.get(formula).clamp(0.0, MOST) as usize
    }

    /// From shares of the window to a pixel.
    fn spot(&self, x: &Formula, y: &Formula) -> (f32, f32) {
        // Far away is far enough, and keeps the sums below in range.
        let at = |share: f32, size: f32| (share * size).clamp(-20_000.0, 20_000.0);
        (at(self.get(x), self.w), at(self.get(y), self.h))
    }

    fn layer(&mut self, layer: &Layer, shades: &Shades) {
        match &layer.shape {
            Shape::Area { y, to, fade } => self.area(layer, shades, y, to, fade),
            Shape::Bars { count, x, y, width, height } => {
                let n = self.count(count);
                for i in 0..n {
                    self.point(i, n);
                    let (x, y) = self.spot(x, y);
                    let (w, h) = (self.get(width) * self.w, self.get(height) * self.h);
                    let sides = [x.min(x + w), y.min(y + h), x.max(x + w), y.max(y + h)];
                    self.bar(shades[usize::from(self.shade(layer))], self.strength(&layer.alpha), layer.add, sides);
                }
            }
            Shape::Line { count, x, y, width, glow, closed } => {
                let n = self.count(count);
                self.clear_mask();
                let mut points = Vec::with_capacity(n + 1);
                for i in 0..n {
                    self.point(i, n);
                    let (width, glow) = (self.get(width) * self.scale / 2.0, self.get(glow) * self.scale);
                    points.push((self.spot(x, y), width, glow, self.strength(&layer.alpha), self.shade(layer)));
                }
                if *closed && n > 2 {
                    points.push(points[0]);
                }
                for pair in points.windows(2) {
                    let (a, b) = (pair[0], pair[1]);
                    self.stroke(a.0, b.0, a.1, a.2, a.3, a.4);
                }
                self.pour(shades, layer.add);
            }
            Shape::Dots { count, x, y, end, size, glow } => {
                let n = self.count(count);
                self.clear_mask();
                for i in 0..n {
                    self.point(i, n);
                    let a = self.spot(x, y);
                    let b = end.as_ref().map_or(a, |[x, y]| self.spot(x, y));
                    let (size, glow) = (self.get(size) * self.scale / 2.0, self.get(glow) * self.scale);
                    self.stroke(a, b, size, glow, self.strength(&layer.alpha), self.shade(layer));
                }
                self.pour(shades, layer.add);
            }
        }
    }

    fn clear_mask(&mut self) {
        self.mask.clear();
        self.mask.resize(self.out.len(), (0, 0));
    }

    /// Draws a stroke with round ends into the mask. Where strokes meet, the stronger one wins.
    fn stroke(&mut self, a: (f32, f32), b: (f32, f32), half: f32, glow: f32, alpha: f32, shade: u8) {
        let (half, glow) = (half.clamp(0.0, 2000.0), glow.clamp(0.0, 2000.0));
        if alpha < 1.0 || half <= 0.0 {
            return;
        }
        let reach = half + glow + 1.0;
        let span = |low: f32, high: f32, from: i32, to: i32| {
            (((low - reach).floor() as i32).max(from), ((high + reach).ceil() as i32 + 1).min(to))
        };
        let [left, top, right, bottom] = self.clip;
        let (x0, x1) = span(a.0.min(b.0), a.0.max(b.0), left, right);
        let (y0, y1) = span(a.1.min(b.1), a.1.max(b.1), top, bottom);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let long = (dx * dx + dy * dy).max(1e-6);
        for y in y0..y1 {
            let py = y as f32 + 0.5 - a.1;
            for x in x0..x1 {
                let px = x as f32 + 0.5 - a.0;
                let along = ((px * dx + py * dy) / long).clamp(0.0, 1.0);
                let (ex, ey) = (px - along * dx, py - along * dy);
                let far = ex * ex + ey * ey;
                if far >= reach * reach {
                    continue;
                }
                let distance = far.sqrt() - half;
                let core = (0.5 - distance).clamp(0.0, 1.0);
                let halo = if glow > 0.0 { (1.0 - distance / glow).clamp(0.0, 1.0) } else { 0.0 };
                let strength = (alpha * core.max(halo * halo * 0.6)) as u8;
                let pixel = &mut self.mask[(y * self.wide + x) as usize];
                if strength > pixel.0 {
                    *pixel = (strength, shade);
                }
            }
        }
    }

    fn pour(&mut self, shades: &Shades, add: bool) {
        for (pixel, (strength, shade)) in self.out.iter_mut().zip(&self.mask) {
            if *strength > 0 {
                put(pixel, shades[usize::from(*shade)], u32::from(*strength), add);
            }
        }
    }

    fn area(&mut self, layer: &Layer, shades: &Shades, y: &Formula, to: &Formula, fade: &Formula) {
        let [left, top, right, bottom] = self.clip;
        for x in left..right {
            self.scope.own[P] = (x as f32 + 0.5) / self.w;
            let alpha = self.strength(&layer.alpha);
            if alpha < 1.0 {
                continue;
            }
            let (a, b) = (self.get(y) * self.h, self.get(to) * self.h);
            let (from, end) = (a.min(b), a.max(b));
            let color = shades[usize::from(self.shade(layer))];
            // How much is left at the second curve.
            let rest = self.get(fade).clamp(0.0, 1.0);
            for y in (from.floor() as i32).max(top)..(end.ceil() as i32).min(bottom) {
                let edge = (y as f32 + 1.0 - from).min(end - y as f32).clamp(0.0, 1.0);
                let share = ((y as f32 + 0.5 - a) / (b - a)).clamp(0.0, 1.0);
                let strength = alpha * edge * (1.0 + (rest - 1.0) * share);
                put(&mut self.out[(y * self.wide + x) as usize], color, strength as u32, layer.add);
            }
        }
    }

    fn bar(&mut self, color: u32, alpha: f32, add: bool, [x0, y0, x1, y1]: [f32; 4]) {
        let [left, top, right, bottom] = self.clip;
        let part = |at: i32, low: f32, high: f32| (high.min(at as f32 + 1.0) - low.max(at as f32)).clamp(0.0, 1.0);
        for y in (y0.floor() as i32).max(top)..(y1.ceil() as i32).min(bottom) {
            for x in (x0.floor() as i32).max(left)..(x1.ceil() as i32).min(right) {
                let strength = alpha * part(x, x0, x1) * part(y, y0, y1);
                put(&mut self.out[(y * self.wide + x) as usize], color, strength as u32, add);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paint(colors: &str, layer: &str, below: Option<Color32>) -> Vec<u32> {
        let sheets = if layer.is_empty() { String::new() } else { format!(r#"{{"layers": [{layer}]}}"#) };
        let json = format!(r#"{{"colors": {{{colors}}}, "effects": {{"places": {{"window": [{sheets}]}}}}}}"#);
        let picture = Look::read(json.as_bytes()).unwrap().paint(true, (40, 40), 1.0, Color32::BLACK, below);
        for pixel in &picture {
            let [a, r, g, b] = pixel.to_be_bytes();
            assert!(r <= a && g <= a && b <= a, "{layer}: brighter than its alpha");
        }
        picture
    }

    #[test]
    fn draws_every_shape_where_it_belongs() {
        let at = |layer: &str, x: usize, y: usize| paint("", layer, None)[y * 40 + x] & 0xff_ffff;
        let area = r##"{"draw": "area", "y": 0.5, "color": "#ff0000"}"##;
        assert_eq!((at(area, 20, 10), at(area, 20, 30)), (0, 0xff0000));
        let line = r##"{"draw": "line", "count": 2, "x": "p", "y": 0.5, "width": 4, "color": "#00ff00"}"##;
        assert_eq!((at(line, 20, 20), at(line, 20, 5)), (0x00ff00, 0));
        let dot = r##"{"draw": "dots", "count": 1, "x": 0, "y": 0, "size": 6, "color": "#0000ff"}"##;
        assert_eq!((at(dot, 0, 0), at(dot, 10, 10)), (0x0000ff, 0));
        let bar = r##"{"draw": "bars", "count": 1, "x": 0, "y": 0, "width": 1, "height": 0.5, "color": "#fff"}"##;
        assert_eq!((at(bar, 5, 5), at(bar, 5, 35)), (0xffffff, 0));
    }

    #[test]
    fn draws_gradients() {
        let right = r##""window": {"angle": 90, "stops": ["#ff0000", "#000000"]}"##;
        let red = |picture: &[u32], x: usize, y: usize| picture[y * 40 + x] >> 16 & 255;
        let picture = paint(right, "", None);
        assert!(red(&picture, 0, 5) > 245 && red(&picture, 39, 5) < 10 && red(&picture, 20, 0) == red(&picture, 20, 39));
        let see_through = r##""window": {"stops": ["#ff000080", "#ff000080"]}"##;
        assert_eq!(paint(see_through, "", None)[0] >> 24, 128);
        assert_eq!(paint(see_through, "", Some(Color32::WHITE))[0] >> 24, 255, "nothing shows through a solid window");
    }

    #[test]
    fn survives_wild_numbers() {
        for v in ["1/0", "exp(999)", "-exp(999)", "0-9999999", "9999999", "sqrt(-1)"] {
            for shape in [
                format!(r#""draw":"area","y":"{v}","to":"-({v})","fade":"{v}""#),
                format!(r#""draw":"line","count":"{v}","x":"{v}","y":"{v}","width":"{v}","glow":"{v}""#),
                format!(r#""draw":"line","count":3,"x":"p*({v})","y":"{v}","width":3,"glow":2"#),
                format!(r#""draw":"dots","count":3,"x":"{v}","y":"p","x2":"{v}","y2":"{v}","size":"{v}""#),
                format!(r#""draw":"bars","count":3,"x":"{v}","y":"{v}","width":"{v}","height":"{v}""#),
            ] {
                paint("", &format!("{{{shape}}}"), None);
            }
        }
    }
}
