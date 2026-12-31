//! Colors, fonts and icons.

use std::cell::Cell;
use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use egui::epaint::Shadow;
use egui::style::{ScrollStyle, WidgetVisuals};
use egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Stroke, TextStyle, Theme, Ui,
};
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use winreg::RegKey;

use crate::look::Look;

#[derive(Clone, Copy)]
pub struct Colors {
    pub primary: Color32,
    pub on_primary: Color32,
    pub soft: Color32,
    pub on_soft: Color32,
    pub paper: Color32,
    pub card: Color32,
    pub side: Color32,
    pub hover: Color32,
    pub hover_strong: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub line: Color32,
    pub danger: Color32,
    pub warn: Color32,
    /// Menus, dialogs and what lies on top of a card. Never see-through.
    pub raised: Color32,
    /// The pages themselves. Transparent if there is a picture behind them.
    pub page: Color32,
    /// How round corners are, compared to the usual look.
    roundness: f32,
}

impl Colors {
    /// `usual` is the radius without a theme.
    pub fn round(&self, usual: u8) -> u8 {
        (f32::from(usual) * self.roundness).round().min(18.0) as u8
    }

    /// `color` while the mouse is over it.
    pub fn hovered(&self, color: Color32) -> Color32 {
        color.blend(self.hover)
    }
}

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

const LIGHT: Colors = Colors {
    primary: hex(0x2f6b57),
    on_primary: hex(0xffffff),
    soft: hex(0xd7e6dd),
    on_soft: hex(0x17382d),
    paper: hex(0xf6f4ee),
    card: hex(0xffffff),
    side: hex(0xfbfaf6),
    hover: hex(0xefece3),
    hover_strong: hex(0xe9e5da),
    text: hex(0x20241f),
    muted: hex(0x666b62),
    line: hex(0xe0dccf),
    danger: hex(0xb3402e),
    warn: hex(0x8f5d0c),
    raised: hex(0xffffff),
    page: hex(0xf6f4ee),
    roundness: 1.0,
};

const DARK: Colors = Colors {
    primary: hex(0x8fcdb5),
    on_primary: hex(0x0b3528),
    soft: hex(0x29443a),
    on_soft: hex(0xd3ebe0),
    paper: hex(0x131613),
    card: hex(0x1b1f1b),
    side: hex(0x181b18),
    hover: hex(0x212621),
    hover_strong: hex(0x2a302a),
    text: hex(0xe6e9e2),
    muted: hex(0xa0a79c),
    line: hex(0x303630),
    danger: hex(0xf0998a),
    warn: hex(0xe6b566),
    raised: hex(0x1b1f1b),
    page: hex(0x131613),
    roundness: 1.0,
};

thread_local! {
    /// For light and for dark. Only the thread of the window draws.
    static COLORS: Cell<[Colors; 2]> = const { Cell::new([LIGHT, DARK]) };
}

pub fn colors(ui: &Ui) -> Colors {
    of(ui.visuals().dark_mode)
}

pub fn of(is_dark: bool) -> Colors {
    COLORS.get()[usize::from(is_dark)]
}

/// What a theme leaves out stays as it is without one.
fn with_look(look: &Look, is_dark: bool) -> Colors {
    let usual = if is_dark { DARK } else { LIGHT };
    let color = |name: &str, usual: Color32| look.color(name, is_dark).unwrap_or(usual);
    let paper = Color32::BLACK.blend(color("bg", usual.paper));
    let raised = paper.blend(color("raised", usual.raised));
    let primary = paper.blend(color("accent", usual.primary));
    let text = paper.blend(color("text", usual.text));
    let hover = color("hover", usual.hover);
    let has_backdrop = look.has_backdrop(is_dark);
    Colors {
        primary,
        on_primary: color("on-accent", usual.on_primary),
        soft: mix(raised, primary, 0.24),
        on_soft: color("accent-text", text),
        paper,
        card: if has_backdrop { raised.gamma_multiply(0.86) } else { raised },
        side: color("panel", raised),
        hover,
        hover_strong: if hover.is_opaque() { mix(hover, text, 0.06) } else { hover.gamma_multiply(1.5_f32.min(255.0 / f32::from(hover.a().max(1)))) },
        text,
        muted: color("dim", usual.muted),
        line: color("line", usual.line),
        danger: color("danger", usual.danger),
        warn: usual.warn,
        raised,
        page: if has_backdrop { Color32::TRANSPARENT } else { paper },
        roundness: look.radius.map_or(1.0, |radius| radius / 12.0),
    }
}

pub const TAG_COLORS: [&str; 8] =
    ["#3B8068", "#3F7CAC", "#7566B8", "#B65C8D", "#C65D4B", "#C98A2B", "#7A8B3C", "#6B7280"];

/// Reads "#RRGGBB".
pub fn tag_color(color: &str) -> Color32 {
    u32::from_str_radix(color.trim_start_matches('#'), 16).map_or(Color32::GRAY, hex)
}

/// `amount` of 0 is only `from`, 1 is only `to`.
pub fn mix(from: Color32, to: Color32, amount: f32) -> Color32 {
    from.lerp_to_gamma(to, amount)
}

// ------------------------------------------------------------------- fonts

pub fn text(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

/// Every letter has the same width.
pub fn code(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("code".into()))
}

pub fn symbols(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("symbols".into()))
}

/// Characters of the icon font that comes with Windows.
pub mod icon {
    pub const ADD: &str = "\u{e710}";
    pub const AI: &str = "\u{e945}";
    pub const ARROW: &str = "\u{e72a}";
    pub const BACK: &str = "\u{e72b}";
    pub const BOX: &str = "\u{e739}";
    pub const BELL: &str = "\u{ea8f}";
    pub const CHART: &str = "\u{e9d2}";
    pub const CHECK: &str = "\u{e73e}";
    pub const CLIP: &str = "\u{e723}";
    pub const CLOCK: &str = "\u{e823}";
    pub const CLOSE: &str = "\u{e711}";
    pub const DOWN: &str = "\u{e74b}";
    pub const DRAW: &str = "\u{ee56}";
    pub const EDIT: &str = "\u{e70f}";
    pub const FILTER: &str = "\u{e71c}";
    pub const FIT: &str = "\u{e9a6}";
    pub const FLAG: &str = "\u{e7c1}";
    pub const FOLDER: &str = "\u{e8b7}";
    pub const GRAPH: &str = "\u{f003}";
    pub const GRID: &str = "\u{f0e2}";
    pub const INFO: &str = "\u{e946}";
    pub const LEFT: &str = "\u{e76b}";
    pub const LINE: &str = "\u{e738}";
    pub const LINK: &str = "\u{e71b}";
    pub const LIST: &str = "\u{e8fd}";
    pub const MARKER: &str = "\u{e7e6}";
    pub const MENU: &str = "\u{e700}";
    pub const MORE: &str = "\u{e712}";
    pub const NOTE: &str = "\u{e70b}";
    pub const OPENED: &str = "\u{e70d}";
    pub const OVAL: &str = "\u{ea3a}";
    pub const PASTE: &str = "\u{e77f}";
    pub const PEN: &str = "\u{e76d}";
    pub const PHOTO: &str = "\u{e722}";
    pub const PIN: &str = "\u{e718}";
    pub const PLAN: &str = "\u{e9d5}";
    pub const PLAY: &str = "\u{e768}";
    pub const POINTER: &str = "\u{e8b0}";
    pub const PREVIEW: &str = "\u{e890}";
    pub const REDO: &str = "\u{e7a6}";
    pub const RESTORE: &str = "\u{e7a7}";
    pub const RIGHT: &str = "\u{e76c}";
    pub const RUBBER: &str = "\u{e75c}";
    pub const SEARCH: &str = "\u{e721}";
    pub const SETTINGS: &str = "\u{e713}";
    pub const SORT: &str = "\u{e8cb}";
    pub const TAG: &str = "\u{e8ec}";
    pub const TASK: &str = "\u{e73a}";
    pub const TEXT: &str = "\u{e8d2}";
    pub const TIDY: &str = "\u{e8a9}";
    pub const TRASH: &str = "\u{e74d}";
    pub const UNDO: &str = "\u{e7a7}";
    pub const UP: &str = "\u{e74a}";
    pub const WEB: &str = "\u{e774}";
}

/// Fonts are mapped and not read: Windows shares these pages with every other program, and only
/// the parts that are used get loaded at all.
fn system_font(name: &str) -> Option<&'static [u8]> {
    // They stay for as long as the app runs, so none is mapped twice.
    static MAPPED: Mutex<Option<HashMap<PathBuf, &'static [u8]>>> = Mutex::new(None);
    let windows = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
    let path = Path::new(&windows).join("Fonts").join(name); // `name` may also be a whole path
    let mut mapped = MAPPED.lock().ok()?;
    let mapped = mapped.get_or_insert_default();
    if let Some(font) = mapped.get(&path) {
        return Some(font);
    }
    let file = File::open(&path).ok()?;
    // SAFETY: Windows protects its fonts from being changed while they are in use.
    let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    let font: &'static [u8] = Box::leak(Box::new(map));
    mapped.insert(path, font);
    Some(font)
}

/// Finds an installed font by the name that programs show, like "Cascadia Mono" or "Cambria Bold".
fn installed_font(name: &str) -> Option<FontData> {
    const FONTS: &str = "Software\\Microsoft\\Windows NT\\CurrentVersion\\Fonts";
    [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER].into_iter().find_map(|root| {
        let key = RegKey::predef(root).open_subkey(FONTS).ok()?;
        // "Cambria & Cambria Math (TrueType)" is one file with two fonts.
        let (entry, index) = key.enum_values().flatten().find_map(|(entry, _)| {
            let names = entry.rsplit_once(" (").map_or(entry.as_str(), |(names, _)| names);
            let index = names.split(" & ").position(|other| {
                other.eq_ignore_ascii_case(name) || other.strip_suffix(" Regular").is_some_and(|other| other.eq_ignore_ascii_case(name))
            })?;
            Some((entry, index))
        })?;
        let mut data = FontData::from_static(system_font(&key.get_value::<String, _>(entry).ok()?)?);
        data.index = index as u32;
        Some(data)
    })
}

/// Uses the first of these fonts that is installed, and the usual one for what it does not have.
pub fn set_fonts(ctx: &Context, names: &[String]) {
    let mut fonts = fonts();
    if let Some((name, regular)) = names.iter().find_map(|name| Some((name, installed_font(name)?))) {
        let heavier = [" SemiBold", " Semibold", " Bold"].into_iter().find_map(|kind| installed_font(&format!("{name}{kind}")));
        let bold = heavier.unwrap_or_else(|| regular.clone());
        for (id, data, families) in [
            ("theme", regular, vec![FontFamily::Proportional, FontFamily::Monospace]),
            ("theme-bold", bold, vec![FontFamily::Name("bold".into())]),
        ] {
            fonts.font_data.insert(id.into(), Arc::new(data));
            for family in families {
                fonts.families.entry(family).or_default().insert(0, id.into());
            }
        }
    }
    ctx.set_fonts(fonts);
}

fn fonts() -> FontDefinitions {
    static LOADED: OnceLock<Vec<(&str, &[u8])>> = OnceLock::new();
    let loaded = LOADED.get_or_init(|| {
        // Later ones fill in for characters the earlier ones do not have.
        ["segoeui.ttf", "seguisb.ttf", "SegoeIcons.ttf", "segmdl2.ttf", "seguisym.ttf", "seguiemj.ttf", "msyh.ttc", "malgun.ttf", "CascadiaMono.ttf", "consola.ttf"]
            .into_iter()
            .filter_map(|name| Some((name, system_font(name)?)))
            .collect()
    });
    let has = |name: &str| loaded.iter().any(|(other, _)| *other == name);
    let family = |names: &[&str]| -> Vec<String> {
        let rest = ["segoeui.ttf", "seguisym.ttf", "seguiemj.ttf", "msyh.ttc", "malgun.ttf"];
        let mut all: Vec<String> = Vec::new();
        for name in names.iter().chain(&rest).filter(|name| has(name)) {
            if !all.iter().any(|other| other == name) {
                all.push(name.to_string());
            }
        }
        all
    };

    let mut fonts = FontDefinitions::empty();
    fonts.families.insert(FontFamily::Proportional, family(&[]));
    fonts.families.insert(FontFamily::Monospace, family(&[]));
    fonts.families.insert(FontFamily::Name("code".into()), family(if has("CascadiaMono.ttf") { &["CascadiaMono.ttf"] } else { &["consola.ttf"] }));
    fonts.families.insert(FontFamily::Name("bold".into()), family(&["seguisb.ttf"]));
    fonts.families.insert(FontFamily::Name("symbols".into()), family(&["SegoeIcons.ttf", "segmdl2.ttf"]));
    for (name, bytes) in loaded {
        let mut data = FontData::from_static(bytes);
        if matches!(*name, "SegoeIcons.ttf" | "segmdl2.ttf") {
            data.tweak.y_offset_factor = 0.09; // on one level with the text next to it
        }
        if *name == "CascadiaMono.ttf" {
            data.tweak.y_offset_factor = 0.3;
        }
        fonts.font_data.insert(name.to_string(), Arc::new(data));
    }
    fonts
}

// ------------------------------------------------------------------- style

/// Sizes in the code are for this size of normal text. For other sizes everything grows together:
/// text, icons, buttons and the space between them.
const DRAWN_FOR: f32 = 14.0;
pub const FONT_SIZES: [u8; 6] = [13, 14, 16, 18, 20, 22];
pub const FONT_SIZE: u8 = 16;

/// Set directly, because `set_zoom_factor` would convert the size of a window that it does not know yet.
pub fn set_font_size(ctx: &Context, size: u8) {
    ctx.options_mut(|options| {
        options.zoom_factor = f32::from(size) / DRAWN_FOR;
        // The keys are handled by the view, which also stores the size.
        options.zoom_with_keyboard = false;
    });
    ctx.request_repaint();
}

pub fn install(ctx: &Context) {
    // Small circles would be scaled pictures otherwise, and those are not smooth.
    ctx.tessellation_options_mut(|options| options.prerasterized_discs = false);
    set_fonts(ctx, &[]);
    set_look(ctx, None);
}

/// Everything about a theme but its fonts.
pub fn set_look(ctx: &Context, look: Option<&Look>) {
    COLORS.set(look.map_or([LIGHT, DARK], |look| [with_look(look, false), with_look(look, true)]));
    for theme in [Theme::Light, Theme::Dark] {
        ctx.style_mut_of(theme, |style| {
            let c = of(theme == Theme::Dark);
            style.text_styles = [
                (TextStyle::Small, text(13.0)),
                (TextStyle::Body, text(14.0)),
                (TextStyle::Button, text(14.0)),
                (TextStyle::Monospace, text(14.0)),
                (TextStyle::Heading, bold(24.0)),
            ]
            .into();
            // Moving things and a blinking caret would mean drawing without anybody doing anything.
            style.animation_time = 0.0;
            style.scroll_animation = egui::style::ScrollAnimation::none();
            style.visuals.text_cursor.blink = false;
            style.visuals.text_cursor.stroke = Stroke::new(2.0, c.primary);
            style.interaction.selectable_labels = false;
            style.interaction.tooltip_delay = 0.4;

            style.spacing.item_spacing = egui::vec2(10.0, 8.0);
            style.spacing.button_padding = egui::vec2(12.0, 7.0);
            style.spacing.interact_size.y = 34.0;
            style.spacing.icon_spacing = 8.0;
            style.spacing.default_area_size.y = 640.0; // menus are not cut off before that
            style.spacing.menu_margin = Margin::same(8);
            style.spacing.scroll = ScrollStyle { bar_width: 8.0, floating_width: 4.0, ..ScrollStyle::floating() };
            // It would be a bar of plain color on top of a picture.
            style.spacing.scroll.fade.strength = if c.page == Color32::TRANSPARENT { 0.0 } else { 1.0 };

            let v = &mut style.visuals;
            v.panel_fill = c.paper;
            v.window_fill = c.raised;
            v.window_stroke = Stroke::new(1.0, c.line);
            v.extreme_bg_color = c.raised;
            v.text_edit_bg_color = Some(c.card);
            v.faint_bg_color = c.hover;
            v.weak_text_color = Some(c.muted);
            v.hyperlink_color = c.primary;
            v.error_fg_color = c.danger;
            v.warn_fg_color = c.warn;
            v.selection.bg_fill = mix(c.raised, c.primary, 0.3);
            v.selection.stroke = Stroke::new(1.0, c.primary);
            v.window_corner_radius = CornerRadius::same(c.round(14));
            v.menu_corner_radius = CornerRadius::same(c.round(10));
            let shadow = Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(40) };
            v.popup_shadow = shadow;
            v.window_shadow = shadow;

            let look = |fill: Color32, border: Color32, text: Color32| WidgetVisuals {
                bg_fill: fill,
                weak_bg_fill: fill,
                bg_stroke: Stroke::new(1.0, border),
                corner_radius: CornerRadius::same(c.round(8)),
                fg_stroke: Stroke::new(1.0, text),
                expansion: 0.0,
            };
            v.widgets.noninteractive = look(c.card, c.line, c.text);
            v.widgets.inactive = look(c.hover, c.line, c.text);
            v.widgets.hovered = look(c.hover_strong, c.line, c.text);
            v.widgets.active = look(c.hover_strong, c.primary, c.text);
            v.widgets.open = look(c.hover_strong, c.line, c.text);
        });
    }
}
