//! Theme engine: TOML parsing, color palette, remap classifier.
//!
//! A lot of the configuration structs below (`BorderConfig`, `SpinnerConfig`,
//! `MarkdownConfig`, `ToolCallConfig`, `DiffConfig`, `EffectsConfig`, etc.) are
//! scaffolding for features we haven't wired up yet — the current "Path A"
//! recolor pipeline only consumes `palette`. They're kept so the themes can
//! declare them and so we can plug them into future features without reshaping
//! the TOML format. Hence the module-level `allow(dead_code)`.

#![allow(dead_code)]

use anyhow::{Context, Result};
use ratatui_core::style::{Color, Style};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::PathBuf;

use crate::config::Settings;

/// Metadata for a discovered theme (before full loading)
#[derive(Debug, Clone)]
pub struct ThemeMeta {
    pub name: String,
    pub description: Option<String>,
    pub path: PathBuf,
    pub bundled: bool,
}

/// Fully loaded and resolved theme
#[derive(Debug, Clone)]
pub struct Theme {
    pub meta: ThemeMeta,
    pub palette: ResolvedPalette,
    pub borders: BorderConfig,
    pub spinner: SpinnerConfig,
    pub markdown: MarkdownConfig,
    pub status_bar: StatusBarConfig,
    pub tool_call: ToolCallConfig,
    pub diff: DiffConfig,
    pub assistant_message: MessageConfig,
    pub user_message: MessageConfig,
    pub effects: EffectsConfig,
}

impl Default for Theme {
    fn default() -> Self {
        // Fallback: spacecraft telemetry defaults
        Self {
            meta: ThemeMeta {
                name: "default".into(),
                description: Some("Built-in fallback".into()),
                path: PathBuf::new(),
                bundled: true,
            },
            palette: ResolvedPalette::default(),
            borders: BorderConfig::default(),
            spinner: SpinnerConfig::default(),
            markdown: MarkdownConfig::default(),
            status_bar: StatusBarConfig::default(),
            tool_call: ToolCallConfig::default(),
            diff: DiffConfig::default(),
            assistant_message: MessageConfig::default(),
            user_message: MessageConfig::default(),
            effects: EffectsConfig::default(),
        }
    }
}

impl Theme {
    pub fn spinner_style(&self) -> Style {
        Style::default().fg(self.palette.accent_secondary)
    }

    pub fn spinner_label_style(&self) -> Style {
        Style::default().fg(self.palette.foreground)
    }

    pub fn border_color_for_tool(&self, tool_name: &str) -> Color {
        // Polychromatic borders: each tool type gets a distinct color
        if !self.effects.polychromatic_borders {
            return self.palette.resolve_name(&self.borders.color_name);
        }

        match tool_name {
            n if n.contains("Read") || n.contains("read") => self.palette.accent_secondary,
            n if n.contains("Write") || n.contains("write") => self.palette.accent_primary,
            n if n.contains("Bash") || n.contains("bash") => self.palette.cyan.unwrap_or(self.palette.foreground),
            n if n.contains("Search") || n.contains("Glob") => self.palette.accent_tertiary,
            n if n.contains("Edit") || n.contains("edit") => self.palette.highlight,
            _ => self.palette.dim,
        }
    }

    pub fn format_header(&self, text: &str) -> String {
        if self.effects.uppercase_headers {
            text.to_uppercase()
        } else {
            text.to_string()
        }
    }

    /// Remap a foreground RGB triple from Claude Code's palette into the theme's.
    ///
    /// Classification is hue/luminance based so it degrades gracefully if CC
    /// introduces new colors. Exact grayscale is preserved (multiplied into the
    /// theme's foreground tint) so monochrome themes like Amber CRT can flatten
    /// everything into their single accent without losing contrast.
    pub fn remap_fg_rgb(&self, r: u8, g: u8, b: u8) -> (u8, u8, u8) {
        let bucket = classify_rgb(r, g, b);
        let target = match bucket {
            ColorBucket::Black => self.palette.background,
            ColorBucket::White => self.palette.highlight,
            ColorBucket::Gray => self.palette.foreground,
            ColorBucket::Dim => self.palette.dim,
            ColorBucket::Warm => self.palette.accent_primary,
            ColorBucket::Green => self.palette.accent_secondary,
            ColorBucket::Blue => self.palette.accent_tertiary,
            ColorBucket::Magenta => self.palette.highlight,
            ColorBucket::Red => self.palette.error,
        };
        let (tr, tg, tb) = color_to_rgb(target);

        // For grayscale inputs, modulate the target by input luminance so dim
        // grays stay dim and bright grays stay bright — otherwise everything
        // collapses to a single shade.
        match bucket {
            ColorBucket::Gray | ColorBucket::Dim | ColorBucket::White => {
                let lum = luminance(r, g, b);
                modulate((tr, tg, tb), lum)
            }
            _ => (tr, tg, tb),
        }
    }

    /// Remap a background RGB. Backgrounds are more conservative: very dark
    /// colors pass through, colorful backgrounds (diff highlights) get routed
    /// to themed equivalents.
    pub fn remap_bg_rgb(&self, r: u8, g: u8, b: u8) -> (u8, u8, u8) {
        let lum = luminance(r, g, b);
        if lum < 0.06 {
            return color_to_rgb(self.palette.background);
        }
        let bucket = classify_rgb(r, g, b);
        let target = match bucket {
            ColorBucket::Warm => self.palette.accent_primary,
            ColorBucket::Green => self.palette.accent_secondary,
            ColorBucket::Blue => self.palette.accent_tertiary,
            ColorBucket::Red => self.palette.error,
            ColorBucket::Magenta => self.palette.highlight,
            _ => self.palette.muted,
        };
        // Darken the target so it reads as a background, not as full chroma.
        let (tr, tg, tb) = color_to_rgb(target);
        modulate((tr, tg, tb), 0.25)
    }

    /// Minimal theme used by tests.
    pub fn default_minimal() -> Self {
        Self::default()
    }

    /// Read and parse a theme directly from a filesystem path. Used by the
    /// hot-reload watcher — no knowledge of bundled themes or config dirs.
    pub fn load_from_file(path: &std::path::Path) -> Result<Self> {
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("read theme file {}", path.display()))?;
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("theme");
        let mut theme = parse_theme(&content, stem, false)?;
        theme.meta.path = path.to_path_buf();
        Ok(theme)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColorBucket {
    Black,
    White,
    Gray,
    Dim,
    Warm,
    Green,
    Blue,
    Magenta,
    Red,
}

fn classify_rgb(r: u8, g: u8, b: u8) -> ColorBucket {
    let (h, s, l) = rgb_to_hsl(r, g, b);
    if l < 0.05 {
        return ColorBucket::Black;
    }
    if l > 0.92 && s < 0.1 {
        return ColorBucket::White;
    }
    if s < 0.12 {
        return if l < 0.35 { ColorBucket::Dim } else { ColorBucket::Gray };
    }
    // Saturated colors — bucket by hue.
    match h {
        h if !(0.0..=360.0).contains(&h) => ColorBucket::Gray,
        h if h < 15.0 || h >= 345.0 => {
            // Pure red — classify as error if saturation is very high and it's
            // not bright (signaling warning/removed), else warm accent.
            if s > 0.6 && l < 0.55 {
                ColorBucket::Red
            } else {
                ColorBucket::Warm
            }
        }
        h if h < 70.0 => ColorBucket::Warm,       // orange / yellow
        h if h < 170.0 => ColorBucket::Green,     // yellow-green through cyan-ish
        h if h < 260.0 => ColorBucket::Blue,      // cyan through blue
        _ => ColorBucket::Magenta,                 // violet / pink
    }
}

fn luminance(r: u8, g: u8, b: u8) -> f32 {
    // Rec. 709 luma coefficients, normalized 0..=1.
    (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) / 255.0
}

fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d.abs() < f32::EPSILON {
        return (0.0, 0.0, l);
    }
    let s = if l < 0.5 { d / (max + min) } else { d / (2.0 - max - min) };
    let h = if (max - rf).abs() < f32::EPSILON {
        60.0 * ((gf - bf) / d).rem_euclid(6.0)
    } else if (max - gf).abs() < f32::EPSILON {
        60.0 * ((bf - rf) / d + 2.0)
    } else {
        60.0 * ((rf - gf) / d + 4.0)
    };
    let h = if h < 0.0 { h + 360.0 } else { h };
    (h, s, l)
}

/// Scale an RGB triple by a 0..=1 factor.
fn modulate((r, g, b): (u8, u8, u8), factor: f32) -> (u8, u8, u8) {
    let f = factor.clamp(0.0, 1.0);
    (
        ((r as f32) * f).round().clamp(0.0, 255.0) as u8,
        ((g as f32) * f).round().clamp(0.0, 255.0) as u8,
        ((b as f32) * f).round().clamp(0.0, 255.0) as u8,
    )
}

/// Extract an RGB triple from a ratatui Color. Named colors use xterm defaults.
pub fn color_to_rgb(c: Color) -> (u8, u8, u8) {
    match c {
        Color::Rgb(r, g, b) => (r, g, b),
        Color::Indexed(n) => crate::pty::parser::xterm_256_to_rgb(n),
        Color::Black => (0, 0, 0),
        Color::Red => (205, 49, 49),
        Color::Green => (13, 188, 121),
        Color::Yellow => (229, 229, 16),
        Color::Blue => (36, 114, 200),
        Color::Magenta => (188, 63, 188),
        Color::Cyan => (17, 168, 205),
        Color::Gray => (229, 229, 229),
        Color::DarkGray => (102, 102, 102),
        Color::LightRed => (241, 76, 76),
        Color::LightGreen => (35, 209, 139),
        Color::LightYellow => (245, 245, 67),
        Color::LightBlue => (59, 142, 234),
        Color::LightMagenta => (214, 112, 214),
        Color::LightCyan => (41, 184, 219),
        Color::White => (255, 255, 255),
        Color::Reset => (255, 255, 255),
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedPalette {
    pub background: Color,
    pub foreground: Color,
    pub accent_primary: Color,
    pub accent_secondary: Color,
    pub accent_tertiary: Color,
    pub highlight: Color,
    pub dim: Color,
    pub error: Color,
    pub muted: Color,
    pub cyan: Option<Color>,
    pub coral: Option<Color>,
}

impl ResolvedPalette {
    pub fn resolve_name(&self, name: &str) -> Color {
        match name {
            "background" => self.background,
            "foreground" => self.foreground,
            "accent_primary" => self.accent_primary,
            "accent_secondary" => self.accent_secondary,
            "accent_tertiary" => self.accent_tertiary,
            "highlight" => self.highlight,
            "dim" => self.dim,
            "error" => self.error,
            "muted" => self.muted,
            "cyan" => self.cyan.unwrap_or(self.foreground),
            "coral" => self.coral.unwrap_or(self.error),
            hex if hex.starts_with('#') => parse_hex_color(hex).unwrap_or(self.foreground),
            _ => self.foreground,
        }
    }
}

impl Default for ResolvedPalette {
    fn default() -> Self {
        Self {
            background: Color::Rgb(0, 0, 8),
            foreground: Color::Rgb(51, 187, 238),
            accent_primary: Color::Rgb(255, 119, 34),
            accent_secondary: Color::Rgb(51, 221, 170),
            accent_tertiary: Color::Rgb(85, 136, 204),
            highlight: Color::White,
            dim: Color::Rgb(34, 68, 102),
            error: Color::Rgb(255, 51, 68),
            muted: Color::Rgb(10, 21, 32),
            cyan: None,
            coral: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct BorderConfig {
    pub style: String,
    pub color_name: String,
    pub header_bg_name: String,
    pub header_fg_name: String,
    pub overrides: HashMap<String, String>,
}

impl Default for BorderConfig {
    fn default() -> Self {
        Self {
            style: "plain".into(),
            color_name: "dim".into(),
            header_bg_name: "background".into(),
            header_fg_name: "accent_primary".into(),
            overrides: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SpinnerConfig {
    pub frames: Vec<String>,
    pub interval_ms: u64,
    pub alternatives: HashMap<String, SpinnerVariant>,
}

#[derive(Debug, Clone)]
pub struct SpinnerVariant {
    pub frames: Vec<String>,
    pub interval_ms: u64,
}

impl Default for SpinnerConfig {
    fn default() -> Self {
        Self {
            frames: vec!["⣾", "⣽", "⣻", "⢿", "⡿", "⣟", "⣯", "⣷"]
                .into_iter()
                .map(String::from)
                .collect(),
            interval_ms: 80,
            alternatives: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct MarkdownConfig {
    pub heading_style_spec: String,
    pub code_bg: Option<Color>,
    pub code_fg: Option<Color>,
    pub inline_code_fg: Option<Color>,
}

#[derive(Debug, Clone, Default)]
pub struct StatusBarConfig {
    pub bg: Option<Color>,
    pub fg: Option<Color>,
    pub separator: String,
    pub format: String,
}

#[derive(Debug, Clone, Default)]
pub struct ToolCallConfig {
    pub header_bg: Option<Color>,
    pub header_fg: Option<Color>,
    pub border_color: Option<Color>,
    pub content_bg: Option<Color>,
    pub label_format: String,
}

#[derive(Debug, Clone)]
pub struct DiffConfig {
    pub added_fg: Color,
    pub added_bg: Color,
    pub removed_fg: Color,
    pub removed_bg: Color,
    pub context_fg: Color,
    pub hunk_header_fg: Color,
}

impl Default for DiffConfig {
    fn default() -> Self {
        Self {
            added_fg: Color::Rgb(51, 221, 170),
            added_bg: Color::Rgb(5, 21, 16),
            removed_fg: Color::Rgb(255, 85, 102),
            removed_bg: Color::Rgb(21, 5, 8),
            context_fg: Color::Rgb(34, 68, 102),
            hunk_header_fg: Color::Rgb(85, 136, 204),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct MessageConfig {
    pub fg: Option<Color>,
    pub name_fg: Option<Color>,
    pub prompt_char: Option<String>,
}

#[derive(Debug, Clone)]
pub struct EffectsConfig {
    pub scanlines: bool,
    pub flicker: bool,
    pub uppercase_headers: bool,
    pub polychromatic_borders: bool,
    pub component_numbering: bool,
}

impl Default for EffectsConfig {
    fn default() -> Self {
        Self {
            scanlines: false,
            flicker: false,
            uppercase_headers: true,
            polychromatic_borders: false,
            component_numbering: false,
        }
    }
}

// --- Theme Engine ---

pub struct ThemeEngine {
    theme_dirs: Vec<PathBuf>,
    bundled_themes: Vec<(&'static str, &'static str)>,
}

impl ThemeEngine {
    pub fn new(settings: &Settings) -> Result<Self> {
        let mut theme_dirs = vec![];

        // User themes directory — XDG-style, same across platforms.
        let user_themes = crate::config::config_dir().join("themes");
        if user_themes.exists() {
            theme_dirs.push(user_themes);
        }

        // Additional dirs from settings
        for dir in &settings.general.extra_theme_dirs {
            let p = PathBuf::from(dir);
            if p.exists() {
                theme_dirs.push(p);
            }
        }

        Ok(Self {
            theme_dirs,
            bundled_themes: vec![
                ("spacecraft-telemetry", include_str!("../../themes/spacecraft-telemetry.toml")),
                ("magi-control", include_str!("../../themes/magi-control.toml")),
                ("amber-crt", include_str!("../../themes/amber-crt.toml")),
                ("phosphor-green", include_str!("../../themes/phosphor-green.toml")),
                ("synthwave", include_str!("../../themes/synthwave.toml")),
            ],
        })
    }

    pub fn discover_themes(&self) -> Result<Vec<ThemeMeta>> {
        let mut themes = Vec::new();

        // Bundled themes
        for (name, content) in &self.bundled_themes {
            let raw: RawThemeFile = toml::from_str(content)
                .with_context(|| format!("failed to parse bundled theme '{name}'"))?;
            themes.push(ThemeMeta {
                name: raw.meta.name.unwrap_or_else(|| name.to_string()),
                description: raw.meta.description,
                path: PathBuf::new(),
                bundled: true,
            });
        }

        // User themes
        for dir in &self.theme_dirs {
            if let Ok(entries) = std::fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().and_then(|e| e.to_str()) == Some("toml") {
                        if let Ok(content) = std::fs::read_to_string(&path) {
                            if let Ok(raw) = toml::from_str::<RawThemeFile>(&content) {
                                let stem = path
                                    .file_stem()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("unknown")
                                    .to_string();
                                themes.push(ThemeMeta {
                                    name: raw.meta.name.unwrap_or(stem),
                                    description: raw.meta.description,
                                    path,
                                    bundled: false,
                                });
                            }
                        }
                    }
                }
            }
        }

        Ok(themes)
    }

    pub fn load_theme(&self, name: &str) -> Result<Theme> {
        // 1. If `name` is an existing path to a .toml, load it directly.
        let candidate = std::path::Path::new(name);
        if candidate.is_file() {
            return Theme::load_from_file(candidate);
        }

        // 2. User themes (so a file in ~/.config/claede/themes/ shadows a bundled one).
        for dir in &self.theme_dirs {
            let path = dir.join(format!("{name}.toml"));
            if path.is_file() {
                return Theme::load_from_file(&path);
            }
        }

        // 3. Bundled themes (compiled-in fallback).
        for (bname, content) in &self.bundled_themes {
            if *bname == name || content.contains(&format!("name = \"{}\"", name)) {
                return parse_theme(content, name, true);
            }
        }

        anyhow::bail!("theme not found: {name}")
    }
}

// --- TOML deserialization types ---

#[derive(Deserialize)]
struct RawThemeFile {
    meta: RawMeta,
    palette: Option<RawPalette>,
    borders: Option<RawBorders>,
    spinner: Option<RawSpinner>,
    effects: Option<RawEffects>,
    // ... other sections parsed similarly
}

#[derive(Deserialize)]
struct RawMeta {
    name: Option<String>,
    description: Option<String>,
    font_hint: Option<String>,
    unicode_level: Option<String>,
}

#[derive(Deserialize)]
struct RawPalette {
    background: Option<String>,
    foreground: Option<String>,
    accent_primary: Option<String>,
    accent_secondary: Option<String>,
    accent_tertiary: Option<String>,
    highlight: Option<String>,
    dim: Option<String>,
    error: Option<String>,
    muted: Option<String>,
    cyan: Option<String>,
    coral: Option<String>,
}

#[derive(Deserialize)]
struct RawBorders {
    style: Option<String>,
    color: Option<String>,
    header_bg: Option<String>,
    header_fg: Option<String>,
    overrides: Option<HashMap<String, String>>,
}

#[derive(Deserialize)]
struct RawSpinner {
    frames: Option<Vec<String>>,
    interval_ms: Option<u64>,
    alternatives: Option<HashMap<String, RawSpinnerVariant>>,
}

#[derive(Deserialize)]
struct RawSpinnerVariant {
    frames: Vec<String>,
    interval_ms: Option<u64>,
}

#[derive(Deserialize)]
struct RawEffects {
    scanlines: Option<bool>,
    flicker: Option<bool>,
    uppercase_headers: Option<bool>,
    polychromatic_borders: Option<bool>,
    component_numbering: Option<bool>,
}

// --- Parsing helpers ---

fn parse_theme(content: &str, name: &str, bundled: bool) -> Result<Theme> {
    let raw: RawThemeFile =
        toml::from_str(content).with_context(|| format!("failed to parse theme '{name}'"))?;

    let palette = resolve_palette(&raw.palette.unwrap_or_default_palette());
    let effects = resolve_effects(&raw.effects);

    Ok(Theme {
        meta: ThemeMeta {
            name: raw.meta.name.unwrap_or_else(|| name.to_string()),
            description: raw.meta.description,
            path: PathBuf::new(),
            bundled,
        },
        palette,
        borders: resolve_borders(&raw.borders),
        spinner: resolve_spinner(&raw.spinner),
        effects,
        // Other sections would be resolved similarly
        ..Theme::default()
    })
}

fn resolve_palette(raw: &RawPalette) -> ResolvedPalette {
    ResolvedPalette {
        background: raw.background.as_deref().and_then(parse_hex_color).unwrap_or(Color::Black),
        foreground: raw.foreground.as_deref().and_then(parse_hex_color).unwrap_or(Color::White),
        accent_primary: raw.accent_primary.as_deref().and_then(parse_hex_color).unwrap_or(Color::Yellow),
        accent_secondary: raw.accent_secondary.as_deref().and_then(parse_hex_color).unwrap_or(Color::Green),
        accent_tertiary: raw.accent_tertiary.as_deref().and_then(parse_hex_color).unwrap_or(Color::Blue),
        highlight: raw.highlight.as_deref().and_then(parse_hex_color).unwrap_or(Color::White),
        dim: raw.dim.as_deref().and_then(parse_hex_color).unwrap_or(Color::DarkGray),
        error: raw.error.as_deref().and_then(parse_hex_color).unwrap_or(Color::Red),
        muted: raw.muted.as_deref().and_then(parse_hex_color).unwrap_or(Color::Black),
        cyan: raw.cyan.as_deref().and_then(parse_hex_color),
        coral: raw.coral.as_deref().and_then(parse_hex_color),
    }
}

fn resolve_borders(raw: &Option<RawBorders>) -> BorderConfig {
    match raw {
        Some(b) => BorderConfig {
            style: b.style.clone().unwrap_or_else(|| "plain".into()),
            color_name: b.color.clone().unwrap_or_else(|| "dim".into()),
            header_bg_name: b.header_bg.clone().unwrap_or_else(|| "background".into()),
            header_fg_name: b.header_fg.clone().unwrap_or_else(|| "accent_primary".into()),
            overrides: b.overrides.clone().unwrap_or_default(),
        },
        None => BorderConfig::default(),
    }
}

fn resolve_spinner(raw: &Option<RawSpinner>) -> SpinnerConfig {
    match raw {
        Some(s) => SpinnerConfig {
            frames: s.frames.clone().unwrap_or_else(|| SpinnerConfig::default().frames),
            interval_ms: s.interval_ms.unwrap_or(80),
            alternatives: s
                .alternatives
                .as_ref()
                .map(|alts| {
                    alts.iter()
                        .map(|(k, v)| {
                            (
                                k.clone(),
                                SpinnerVariant {
                                    frames: v.frames.clone(),
                                    interval_ms: v.interval_ms.unwrap_or(100),
                                },
                            )
                        })
                        .collect()
                })
                .unwrap_or_default(),
        },
        None => SpinnerConfig::default(),
    }
}

fn resolve_effects(raw: &Option<RawEffects>) -> EffectsConfig {
    match raw {
        Some(e) => EffectsConfig {
            scanlines: e.scanlines.unwrap_or(false),
            flicker: e.flicker.unwrap_or(false),
            uppercase_headers: e.uppercase_headers.unwrap_or(true),
            polychromatic_borders: e.polychromatic_borders.unwrap_or(false),
            component_numbering: e.component_numbering.unwrap_or(false),
        },
        None => EffectsConfig::default(),
    }
}

pub fn parse_hex_color(hex: &str) -> Option<Color> {
    let hex = hex.trim_start_matches('#');
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(Color::Rgb(r, g, b))
}

// Helper trait so we can use unwrap_or_default_palette without Option
trait DefaultPalette {
    fn unwrap_or_default_palette(self) -> RawPalette;
}

impl DefaultPalette for Option<RawPalette> {
    fn unwrap_or_default_palette(self) -> RawPalette {
        self.unwrap_or(RawPalette {
            background: None,
            foreground: None,
            accent_primary: None,
            accent_secondary: None,
            accent_tertiary: None,
            highlight: None,
            dim: None,
            error: None,
            muted: None,
            cyan: None,
            coral: None,
        })
    }
}
