//! Theme files: colors, a font, round corners and a picture behind everything, in one JSON file.
//!
//! The format is the one of Music Player, so a theme for one works in the other. Its effects are
//! drawn once, as a still picture: this app is open all day, and something that moves would cost
//! power all day.

mod effects;
mod formula;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use egui::Color32;
use serde_json::{Map, Value};

use effects::{Layer, Shape, Sheet};
use formula::{Formula, Names, OWN};

type Object = Map<String, Value>;

const COLORS: [&str; 13] = [
    "bg", "raised", "hover", "line", "text", "dim", "accent", "accent-text", "on-accent", "danger",
    // These three may also be gradients. There is no widget here, but other apps have one.
    "window", "panel", "widget",
];
/// Larger files are not themes.
const LARGEST: usize = 1 << 20;

/// What shows through where the window is not solid.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Material {
    #[default]
    Solid,
    /// The desktop itself, sharp.
    Clear,
    Mica,
    MicaAlt,
    Acrylic,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Fill {
    Plain(Color32),
    /// Round without an angle. 0 points up, 90 to the right.
    Gradient { angle: Option<f32>, stops: Vec<(f32, Color32)> },
}

impl Fill {
    pub fn color(&self) -> Color32 {
        match self {
            Fill::Plain(color) => *color,
            Fill::Gradient { stops, .. } => stops[0].1,
        }
    }
}

/// A color of its own, or the name of one of the theme.
#[derive(Clone, Debug)]
enum Tint {
    Fixed(Color32),
    Named(String),
}

#[derive(Debug)]
pub struct Look {
    pub name: String,
    /// Set if the theme only works that way.
    pub is_dark: Option<bool>,
    pub material: Material,
    /// The first one that is installed counts.
    pub fonts: Vec<String>,
    pub radius: Option<f32>,
    /// For light and for dark.
    colors: [HashMap<String, Fill>; 2],
    sheets: Vec<Sheet>,
    /// How many names there are in formulas that only other apps have a value for.
    signals: usize,
}

fn object<'a>(value: &'a Value, at: &str) -> Result<&'a Object, String> {
    value.as_object().ok_or(format!("\"{at}\" must be a {{ … }} block"))
}

fn part<'a>(from: &'a Object, key: &str) -> Result<Option<&'a Object>, String> {
    from.get(key).map(|value| object(value, key)).transpose()
}

fn number(value: &Value, at: &str) -> Result<f32, String> {
    value.as_f64().map(|n| n as f32).ok_or(format!("\"{at}\" must be a number"))
}

fn color(text: &str) -> Option<Color32> {
    let hex = text.strip_prefix('#').filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let full: String = match hex.len() {
        3 | 4 => hex.chars().flat_map(|c| [c, c]).collect(),
        6 | 8 => hex.into(),
        _ => return None,
    };
    let n = |i: usize| u8::from_str_radix(full.get(i..i + 2).unwrap_or("ff"), 16).ok();
    Some(Color32::from_rgba_unmultiplied(n(0)?, n(2)?, n(4)?, n(6)?))
}

fn need_color(value: &Value, at: &str) -> Result<Color32, String> {
    let found = value.as_str().and_then(color);
    found.ok_or(format!("\"{at}\" must be a color like \"#ff8800\", or \"#ff880080\" to see through it"))
}

fn fill(value: &Value, at: &str) -> Result<Fill, String> {
    let Some(gradient) = value.as_object() else { return need_color(value, at).map(Fill::Plain) };
    let stops = gradient.get("stops").and_then(Value::as_array).filter(|stops| stops.len() > 1);
    let stops = stops.ok_or(format!("\"{at}\" needs at least two \"stops\""))?;
    let last = (stops.len() - 1) as f32;
    let stop = |(i, stop): (usize, &Value)| match stop.as_array().map(Vec::as_slice) {
        Some([color, place]) => Ok((number(place, at)?.clamp(0.0, 1.0), need_color(color, at)?)),
        _ => Ok((i as f32 / last, need_color(stop, at)?)),
    };
    let stops = stops.iter().enumerate().map(stop).collect::<Result<_, String>>()?;
    let is_round = gradient.get("round").and_then(Value::as_bool) == Some(true);
    let angle = gradient.get("angle").map_or(Ok(180.0), |angle| number(angle, at))?;
    Ok(Fill::Gradient { angle: (!is_round).then_some(angle), stops })
}

fn read_colors(from: &Object, into: &mut HashMap<String, Fill>, is_outer: bool) -> Result<(), String> {
    for (name, value) in from {
        if is_outer && (name == "light" || name == "dark") {
            continue;
        }
        let Some(index) = COLORS.iter().position(|color| color == name) else {
            return Err(format!("\"colors\" has \"{name}\". It can have {}", COLORS.join(", ")));
        };
        let value = if index < 10 { Fill::Plain(need_color(value, name)?) } else { fill(value, name)? };
        into.insert(name.clone(), value);
    }
    Ok(())
}

/// Reads the values of one layer, and tells where a mistake is.
struct Fields<'a> {
    from: &'a Object,
    at: String,
    names: &'a mut Names,
    used: Vec<&'static str>,
}

impl Fields<'_> {
    fn maybe(&mut self, key: &'static str) -> Result<Option<Formula>, String> {
        self.used.push(key);
        let text = match self.from.get(key) {
            None => return Ok(None),
            Some(Value::String(text)) => text.clone(),
            Some(Value::Number(n)) => n.to_string(),
            Some(Value::Bool(is_on)) => u8::from(*is_on).to_string(),
            Some(_) => return Err(format!("{}: \"{key}\" must be a number or a formula", self.at)),
        };
        Formula::read(&text, self.names).map(Some).map_err(|error| format!("{}: \"{key}\" {error}", self.at))
    }

    fn or(&mut self, key: &'static str, usual: f32) -> Result<Formula, String> {
        Ok(self.maybe(key)?.unwrap_or(Formula::Num(usual)))
    }

    fn need(&mut self, key: &'static str) -> Result<Formula, String> {
        self.maybe(key)?.ok_or(format!("{}: \"{key}\" is missing", self.at))
    }

    fn flag(&mut self, key: &'static str) -> bool {
        self.used.push(key);
        self.from.get(key).and_then(Value::as_bool).unwrap_or(false)
    }

    fn layer(mut self) -> Result<Layer, String> {
        self.used.extend(["draw", "color", "note"]);
        let shape = match self.from.get("draw").and_then(Value::as_str).unwrap_or("") {
            "area" => Shape::Area { y: self.need("y")?, to: self.or("to", 1.0)?, fade: self.or("fade", 1.0)? },
            "line" => Shape::Line {
                count: self.or("count", 64.0)?,
                x: self.need("x")?,
                y: self.need("y")?,
                width: self.or("width", 2.0)?,
                glow: self.or("glow", 0.0)?,
                closed: self.flag("closed"),
            },
            "dots" => {
                let end = match (self.maybe("x2")?, self.maybe("y2")?) {
                    (Some(x), Some(y)) => Some([x, y]),
                    (None, None) => None,
                    _ => return Err(format!("{}: \"x2\" and \"y2\" only work together", self.at)),
                };
                Shape::Dots {
                    count: self.need("count")?,
                    x: self.need("x")?,
                    y: self.need("y")?,
                    end,
                    size: self.or("size", 3.0)?,
                    glow: self.or("glow", 0.0)?,
                }
            }
            "bars" => Shape::Bars {
                count: self.or("count", 1.0)?,
                x: self.need("x")?,
                y: self.need("y")?,
                width: self.need("width")?,
                height: self.need("height")?,
            },
            // These go around a picture or change it, and behind a window there is none.
            "halo" | "picture" => return Err(format!("{}: \"halo\" and \"picture\" do not work in \"window\"", self.at)),
            _ => return Err(format!("{}: \"draw\" must be area, line, dots or bars", self.at)),
        };
        let (when, alpha) = (self.or("when", 1.0)?, self.or("alpha", 1.0)?);
        let shade = self.maybe("shade")?.unwrap_or(Formula::Own(formula::P));
        let add = self.flag("add");
        let one = |value: &Value| {
            let text = value.as_str().unwrap_or("");
            match color(text) {
                Some(color) => Ok(Tint::Fixed(color)),
                None if COLORS[..10].contains(&text) => Ok(Tint::Named(text.into())),
                None => Err(format!("{}: \"color\" must be like \"#ff8800\" or a name such as \"accent\"", self.at)),
            }
        };
        let colors = match self.from.get("color") {
            None => vec![Tint::Named("accent".into())],
            Some(Value::Array(all)) if !all.is_empty() => all.iter().map(one).collect::<Result<_, _>>()?,
            Some(value) => vec![one(value)?],
        };
        if let Some(key) = self.from.keys().find(|key| !self.used.contains(&key.as_str())) {
            return Err(format!("{}: \"{key}\" means nothing for this shape", self.at));
        }
        Ok(Layer { shape, when, alpha, shade, colors, add })
    }
}

fn read_sheet(value: &Value, at: &str, names: &mut Names) -> Result<Sheet, String> {
    let from = object(value, at)?;
    if let Some(key) = from.keys().find(|key| !["area", "margin", "still", "layers", "note"].contains(&key.as_str())) {
        return Err(format!("{at}: \"{key}\" is not known. It can have area, margin, still and layers"));
    }
    let mut area = [0.0, 0.0, 1.0, 1.0];
    if let Some(value) = from.get("area") {
        let four = value.as_array().filter(|all| all.len() == 4).ok_or(format!("{at}: \"area\" needs four numbers"))?;
        for (to, value) in area.iter_mut().zip(four) {
            *to = number(value, "area")?.clamp(-1.0, 2.0);
        }
    }
    let margin = from.get("margin").map_or(Ok(0.0), |value| number(value, "margin"))?.clamp(0.0, 400.0);
    let list = from.get("layers").and_then(Value::as_array).ok_or(format!("{at}: \"layers\" must be a [ … ] list"))?;
    let mut layers = Vec::new();
    for (i, value) in list.iter().enumerate() {
        let at = format!("{at}, layer {}", i + 1);
        layers.push(Fields { from: object(value, &at)?, at, names, used: Vec::new() }.layer()?);
    }
    Ok(Sheet { area, margin, layers })
}

impl Look {
    /// The error says what to correct.
    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > LARGEST {
            return Err("This file is too large for a theme".into());
        }
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        let json: Value = serde_json::from_slice(bytes).map_err(|error| format!("Not a valid JSON file: {error}"))?;
        let top = object(&json, "theme")?;
        if !["colors", "sizes", "window", "effects", "mode", "font"].iter().any(|key| top.contains_key(*key)) {
            return Err("There is no theme in this file".into());
        }

        let is_dark = match top.get("mode").map(|mode| mode.as_str().unwrap_or("")) {
            None | Some("system") => None,
            Some("light") => Some(false),
            Some("dark") => Some(true),
            _ => return Err("\"mode\" must be light, dark or system".into()),
        };
        let mut colors = [HashMap::new(), HashMap::new()];
        if let Some(from) = part(top, "colors")? {
            for (set, own) in colors.iter_mut().zip(["light", "dark"]) {
                read_colors(from, set, true)?;
                if let Some(from) = part(from, own)? {
                    read_colors(from, set, false)?;
                }
            }
        }
        let mut radius = None;
        for (name, value) in part(top, "sizes")?.into_iter().flatten() {
            match name.as_str() {
                "radius" => radius = Some(number(value, name)?.clamp(0.0, 40.0)),
                // The size of text is a setting here, and everything else follows it.
                "font" | "small" | "gap" => drop(number(value, name)?),
                _ => return Err(format!("\"sizes\" has \"{name}\". It can have font, small, radius, gap")),
            }
        }
        let material = part(top, "window")?.and_then(|window| window.get("material"));
        let material = match material.map(|material| material.as_str().unwrap_or("")) {
            None | Some("solid") => Material::Solid,
            Some("clear") => Material::Clear,
            Some("mica") => Material::Mica,
            Some("mica-alt") => Material::MicaAlt,
            Some("acrylic") => Material::Acrylic,
            _ => return Err("\"material\" must be solid, clear, mica, mica-alt or acrylic".into()),
        };
        let font = |value: &Value| {
            value.as_str().map(String::from).ok_or("\"font\" must be the name of a font, or a list of names")
        };
        let fonts = match top.get("font") {
            None => Vec::new(),
            Some(Value::Array(all)) => all.iter().map(font).collect::<Result<_, _>>()?,
            Some(value) => vec![font(value)?],
        };

        let (mut names, mut sheets) = (Names::default(), Vec::new());
        if let Some(effects) = part(top, "effects")? {
            for (name, value) in part(effects, "let")?.into_iter().flatten() {
                if OWN.contains(&name.as_str()) || name == "pi" || name == "tau" {
                    return Err(format!("\"let\" can't change \"{name}\""));
                }
                names.lets.insert(name.clone(), value.as_str().map_or_else(|| value.to_string(), Into::into));
            }
            // Other places belong to other apps.
            if let Some(list) = part(effects, "places")?.and_then(|places| places.get("window")) {
                let list = list.as_array().ok_or("\"window\" must be a [ … ] list")?;
                for (i, value) in list.iter().enumerate() {
                    sheets.push(read_sheet(value, &format!("window {}", i + 1), &mut names)?);
                }
            }
        }
        let name = top.get("name").and_then(Value::as_str).unwrap_or("").trim().to_string();
        Ok(Self { name, is_dark, material, fonts, radius, colors, sheets, signals: names.signals.len() })
    }

    pub fn fill(&self, name: &str, is_dark: bool) -> Option<&Fill> {
        self.colors[usize::from(is_dark)].get(name)
    }

    pub fn color(&self, name: &str, is_dark: bool) -> Option<Color32> {
        self.fill(name, is_dark).map(Fill::color)
    }

    /// Whether there is more behind the pages than one solid color.
    pub fn has_backdrop(&self, is_dark: bool) -> bool {
        self.material != Material::Solid || self.has_picture(is_dark)
    }

    /// Whether [`Look::paint`] has something to do.
    pub fn has_picture(&self, is_dark: bool) -> bool {
        !self.sheets.is_empty() || matches!(self.fill("window", is_dark), Some(Fill::Gradient { .. }))
    }
}

/// The folder with the imported themes.
pub struct Themes(PathBuf);

impl Themes {
    pub fn new(data: &Path) -> Self {
        Self(data.join("themes"))
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(format!("{}.json", safe(name)))
    }

    pub fn list(&self) -> Vec<String> {
        let files = std::fs::read_dir(&self.0).into_iter().flatten().flatten().map(|file| file.path());
        let files = files.filter(|file| file.extension().is_some_and(|kind| kind.eq_ignore_ascii_case("json")));
        let mut all: Vec<String> = files.filter_map(|file| Some(file.file_stem()?.to_str()?.to_string())).collect();
        all.sort_by_key(|name| name.to_lowercase());
        all
    }

    /// Checks a theme and keeps a copy of it. One with the same name is replaced. Returns the name.
    pub fn import(&self, file: &Path) -> Result<String, String> {
        // Not read before its size is known: somebody may choose a video.
        let size = std::fs::metadata(file).map_err(|error| error.to_string())?.len();
        if size > LARGEST as u64 {
            return Err("This file is too large for a theme".into());
        }
        let bytes = std::fs::read(file).map_err(|error| error.to_string())?;
        let look = Look::read(&bytes)?;
        let stem = file.file_stem().unwrap_or_default().to_string_lossy();
        let name = safe(if look.name.is_empty() { &stem } else { &look.name });
        std::fs::create_dir_all(&self.0).map_err(|error| error.to_string())?;
        std::fs::write(self.file(&name), bytes).map_err(|error| error.to_string())?;
        Ok(name)
    }

    pub fn load(&self, name: &str) -> Result<Look, String> {
        let bytes = std::fs::read(self.file(name)).map_err(|error| format!("Theme \"{name}\" can't be read: {error}"))?;
        Look::read(&bytes).map_err(|error| format!("Theme \"{name}\": {error}"))
    }

    pub fn remove(&self, name: &str) -> std::io::Result<()> {
        std::fs::remove_file(self.file(name))
    }
}

/// A name that Windows accepts for a file.
fn safe(name: &str) -> String {
    let allowed = |c: char| if c.is_control() || r#"\/:*?"<>|"#.contains(c) { '_' } else { c };
    let name: String = name.chars().map(allowed).take(60).collect();
    let name = name.trim_matches([' ', '.']);
    if name.is_empty() { "Theme".into() } else { name.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_colors_for_light_and_dark() {
        let look = Look::read(
            br##"{"name": "A", "window": {"material": "mica"}, "sizes": {"font": 90, "radius": 99},
            "colors": {"accent": "#f00", "dark": {"accent": "#00ff0080"},
                       "window": {"angle": 90, "stops": ["#000", ["#fff", 0.3]]}}}"##,
        )
        .unwrap();
        assert_eq!(look.color("accent", false), Some(Color32::RED));
        assert_eq!(look.color("accent", true), Some(Color32::from_rgba_unmultiplied(0, 255, 0, 128)));
        assert_eq!((look.material, look.radius, look.is_dark), (Material::Mica, Some(40.0), None));
        let stops = vec![(0.0, Color32::BLACK), (0.3, Color32::WHITE)];
        assert_eq!(look.fill("window", true), Some(&Fill::Gradient { angle: Some(90.0), stops }));
        assert!(look.has_picture(true) && look.has_backdrop(true));
    }

    #[test]
    fn says_what_is_wrong() {
        for (json, hint) in [
            ("[]", "theme"),
            ("{}", "no theme"),
            ("{", "JSON"),
            (r##"{"colors": {"acent": "#fff"}}"##, "acent"),
            (r##"{"colors": {"bg": "red"}}"##, "bg"),
            ("{\"colors\": {\"bg\": \"#\u{e9}\u{e9}\"}}", "bg"),
            (r##"{"colors": {"text": {"stops": ["#fff", "#000"]}}}"##, "text"),
            (r##"{"window": {"material": "glass"}}"##, "material"),
            (r##"{"effects": {"places": {"window": [{"layers": [{"draw": "star"}]}]}}}"##, "window 1, layer 1"),
            (r##"{"effects": {"places": {"window": [{"layers": [{"draw": "area", "y": "1 +"}]}]}}}"##, "\"y\""),
            (r##"{"effects": {"places": {"window": [{"layers": [{"draw": "area", "y": 1, "yy": 2}]}]}}}"##, "yy"),
        ] {
            let error = Look::read(json.as_bytes()).unwrap_err();
            assert!(error.contains(hint), "{json}: {error}");
        }
    }

    #[test]
    fn keeps_themes_inside_its_folder() {
        let folder = std::env::temp_dir().join(format!("task-themes-{}", uuid::Uuid::new_v4()));
        let themes = Themes::new(&folder);
        assert!(themes.list().is_empty());
        std::fs::create_dir_all(&folder).unwrap();
        let import = |name: &str, content: &str| {
            std::fs::write(folder.join(name), content).unwrap();
            themes.import(&folder.join(name))
        };
        assert_eq!(import("x.json", r#"{"name": "../..\\up", "mode": "dark"}"#).unwrap(), "_.._up");
        assert_eq!(import("Plain.json", r#"{"mode": "dark"}"#).unwrap(), "Plain");
        assert!(import("bad.json", "{}").is_err());
        assert_eq!(themes.list(), ["_.._up", "Plain"]);
        assert_eq!(themes.load("Plain").unwrap().is_dark, Some(true));
        themes.remove("Plain").unwrap();
        assert!(themes.load("Plain").is_err());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_themes_that_come_with_it_work() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../themes");
        let mut count = 0;
        for file in std::fs::read_dir(folder).unwrap() {
            let file = file.unwrap().path();
            let look = Look::read(&std::fs::read(&file).unwrap()).unwrap_or_else(|error| panic!("{file:?}: {error}"));
            assert_eq!(look.name, file.file_stem().unwrap().to_str().unwrap());
            assert_eq!(look.signals, 0, "{file:?} has a name in a formula that means nothing here");
            count += 1;
        }
        assert!(count >= 8);
    }
}
