//! Colour themes: the terminal palette and the window's own colours.
//!
//! A theme is a terminal palette in Ghostty's theme format (`background = #rrggbb`,
//! `palette = 4=#rrggbb`, …). pmux ships a few, and reads more from `~/.config/pmux/themes/`,
//! `~/.config/ghostty/themes/` and Ghostty's own theme folder, so any Ghostty theme works. The
//! window's colours (sidebar, borders, muted text, selection) are mixed from the palette, so
//! every theme looks whole. "pmux Dark", the default, keeps its hand-picked colours.
//!
//! `[colors]` in `settings.toml` overrides single colours on top of the theme.
use alacritty_terminal::vte::ansi::{NamedColor, Rgb};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicPtr, Ordering};

pub type C = [f32; 4];

pub const fn rgb(r: u8, g: u8, b: u8) -> C {
    [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0]
}

/// The window's colours and the terminal palette.
#[derive(Clone)]
pub struct Theme {
    /// Main area (terminals, editors).
    pub bg: C,
    pub sidebar: C,
    pub header_focus: C,
    /// Panel headers and the tab bar: a band a step off the panel below.
    pub band: C,
    pub band_hover: C,
    pub border: C,
    pub text: C,
    pub muted: C,
    pub faint: C,
    pub accent: C,
    /// Text and knobs drawn on `accent`.
    pub on_accent: C,
    pub hover: C,
    pub select: C,
    /// Terminal selection: stronger than `select`, so it shows over app backgrounds too.
    pub select_term: C,
    pub menu_bg: C,
    pub danger: C,
    /// Git's behind count, deleted files.
    pub behind: C,
    pub guide: C,
    pub guide_active: C,
    /// `accent` at 12%, premultiplied.
    pub drag_tint: C,
    /// Editor: the cursor's line.
    pub current_line: C,
    /// Editor: a search match, premultiplied.
    pub match_bg: C,
    /// A settings switch's track when off.
    pub switch_off: C,
    /// Editor highlighting.
    pub syntax: Syntax,
    /// Terminal: the 16 ANSI colours, default foreground/background, cursor.
    pub ansi: [Rgb; 16],
    pub fg: Rgb,
    pub dim_fg: Rgb,
    pub term_bg: Rgb,
    pub cursor: Rgb,
}

#[derive(Clone)]
pub struct Syntax {
    pub keyword: C,
    pub string: C,
    pub escape: C,
    pub constant: C,
    pub comment: C,
    pub function: C,
    pub kind: C,
    pub property: C,
    pub punctuation: C,
}

/// A theme as written: a terminal palette (Ghostty's format, plus `accent`).
#[derive(Clone)]
struct Palette {
    bg: Rgb,
    fg: Rgb,
    cursor: Option<Rgb>,
    selection: Option<Rgb>,
    accent: Option<Rgb>,
    ansi: [Rgb; 16],
}

pub const DEFAULT: &str = "pmux Dark";

const fn hex(v: u32) -> Rgb {
    Rgb { r: (v >> 16) as u8, g: (v >> 8) as u8, b: v as u8 }
}

/// pmux Dark's palette (after Zed's One Dark).
const DARK_ANSI: [Rgb; 16] = [
    hex(0x1c1c20),
    hex(0xe06c75),
    hex(0x98c379),
    hex(0xe5c07b),
    hex(0x61afef),
    hex(0xc678dd),
    hex(0x56b6c2),
    hex(0xc8c8cc),
    hex(0x5c6370),
    hex(0xf07f88),
    hex(0xb0d88f),
    hex(0xf0d08f),
    hex(0x7dc1ff),
    hex(0xd792ea),
    hex(0x70ccd8),
    hex(0xffffff),
];

/// Themes that come with pmux, in Ghostty's format.
const BUILTIN: &[(&str, &str)] = &[
    (
        "pmux Light",
        "background=#fafafa foreground=#383a42 cursor-color=#526fff selection-background=#d4def8 \
         0=#383a42 1=#e45649 2=#50a14f 3=#c18401 4=#4078f2 5=#a626a4 6=#0184bc 7=#a0a1a7 \
         8=#696c77 9=#e45649 10=#50a14f 11=#c18401 12=#4078f2 13=#a626a4 14=#0184bc 15=#fafafa",
    ),
    (
        "Catppuccin Mocha",
        "background=#1e1e2e foreground=#cdd6f4 cursor-color=#f5e0dc selection-background=#45475a \
         0=#45475a 1=#f38ba8 2=#a6e3a1 3=#f9e2af 4=#89b4fa 5=#f5c2e7 6=#94e2d5 7=#bac2de \
         8=#585b70 9=#f38ba8 10=#a6e3a1 11=#f9e2af 12=#89b4fa 13=#f5c2e7 14=#94e2d5 15=#a6adc8",
    ),
    (
        "Catppuccin Latte",
        "background=#eff1f5 foreground=#4c4f69 cursor-color=#dc8a78 selection-background=#ccd0da \
         0=#5c5f77 1=#d20f39 2=#40a02b 3=#df8e1d 4=#1e66f5 5=#ea76cb 6=#179299 7=#acb0be \
         8=#6c6f85 9=#d20f39 10=#40a02b 11=#df8e1d 12=#1e66f5 13=#ea76cb 14=#179299 15=#bcc0cc",
    ),
    (
        "Dracula",
        "background=#282a36 foreground=#f8f8f2 cursor-color=#f8f8f2 selection-background=#44475a \
         0=#21222c 1=#ff5555 2=#50fa7b 3=#f1fa8c 4=#bd93f9 5=#ff79c6 6=#8be9fd 7=#f8f8f2 \
         8=#6272a4 9=#ff6e6e 10=#69ff94 11=#ffffa5 12=#d6acff 13=#ff92df 14=#a4ffff 15=#ffffff",
    ),
    (
        "Gruvbox Dark",
        "background=#282828 foreground=#ebdbb2 cursor-color=#ebdbb2 selection-background=#504945 \
         0=#282828 1=#cc241d 2=#98971a 3=#d79921 4=#458588 5=#b16286 6=#689d6a 7=#a89984 \
         8=#928374 9=#fb4934 10=#b8bb26 11=#fabd2f 12=#83a598 13=#d3869b 14=#8ec07c 15=#ebdbb2",
    ),
    (
        "Nord",
        "background=#2e3440 foreground=#d8dee9 cursor-color=#eceff4 selection-background=#434c5e \
         0=#3b4252 1=#bf616a 2=#a3be8c 3=#ebcb8b 4=#81a1c1 5=#b48ead 6=#88c0d0 7=#e5e9f0 \
         8=#4c566a 9=#bf616a 10=#a3be8c 11=#ebcb8b 12=#81a1c1 13=#b48ead 14=#8fbcbb 15=#eceff4",
    ),
    (
        "Solarized Dark",
        "background=#002b36 foreground=#839496 cursor-color=#93a1a1 selection-background=#073642 \
         0=#073642 1=#dc322f 2=#859900 3=#b58900 4=#268bd2 5=#d33682 6=#2aa198 7=#eee8d5 \
         8=#586e75 9=#cb4b16 10=#586e75 11=#657b83 12=#839496 13=#6c71c4 14=#93a1a1 15=#fdf6e3",
    ),
    (
        "Solarized Light",
        "background=#fdf6e3 foreground=#657b83 cursor-color=#586e75 selection-background=#eee8d5 \
         0=#073642 1=#dc322f 2=#859900 3=#b58900 4=#268bd2 5=#d33682 6=#2aa198 7=#eee8d5 \
         8=#586e75 9=#cb4b16 10=#586e75 11=#657b83 12=#839496 13=#6c71c4 14=#93a1a1 15=#fdf6e3",
    ),
    (
        "Tokyo Night",
        "background=#1a1b26 foreground=#c0caf5 cursor-color=#c0caf5 selection-background=#283457 \
         0=#15161e 1=#f7768e 2=#9ece6a 3=#e0af68 4=#7aa2f7 5=#bb9af7 6=#7dcfff 7=#a9b1d6 \
         8=#414868 9=#f7768e 10=#9ece6a 11=#e0af68 12=#7aa2f7 13=#bb9af7 14=#7dcfff 15=#c0caf5",
    ),
];

/// Folders with more themes (Ghostty's format, one file per theme, named after it). Earlier
/// folders win.
fn dirs() -> Vec<PathBuf> {
    let home = crate::config::home();
    let mut v = vec![home.join(".config/pmux/themes"), home.join(".config/ghostty/themes")];
    if cfg!(target_os = "macos") {
        v.push("/Applications/Ghostty.app/Contents/Resources/ghostty/themes".into());
    } else {
        v.push("/usr/share/ghostty/themes".into());
    }
    v
}

/// Every theme's name: pmux's own first, then the ones found on disk, sorted.
pub fn names() -> Vec<String> {
    let mut v: Vec<String> = std::iter::once(DEFAULT).chain(BUILTIN.iter().map(|b| b.0)).map(String::from).collect();
    let mut found: Vec<String> = dirs()
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.') && !v.contains(n))
        .collect();
    found.sort_unstable_by_key(|n| n.to_lowercase());
    found.dedup();
    v.extend(found);
    v
}

/// The palette called `name`: a file on disk first (so a user's copy wins), then a built-in.
fn palette(name: &str) -> Result<Option<Palette>, String> {
    if name == DEFAULT {
        return Ok(None);
    }
    if !name.contains(['/', '\\']) && !name.starts_with('.') {
        for d in dirs() {
            if let Ok(s) = std::fs::read_to_string(d.join(name)) {
                return parse(&s.lines().collect::<Vec<_>>()).map(Some).map_err(|e| format!("theme {name}: {e}"));
            }
        }
    }
    match BUILTIN.iter().find(|b| b.0 == name) {
        Some(b) => Ok(Some(parse(&b.1.split_whitespace().collect::<Vec<_>>()).expect("built-in themes parse"))),
        None => Err(format!("no theme named \"{name}\"")),
    }
}

/// Parse `#rrggbb` or `rrggbb`.
pub fn parse_hex(s: &str) -> Option<Rgb> {
    let s = s.trim().trim_matches('"');
    let s = s.strip_prefix('#').unwrap_or(s);
    if s.len() != 6 || !s.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(s, 16).ok().map(hex)
}

/// Ghostty theme lines (`key = value`, `palette = N=#hex`, `# comments`). The built-ins are
/// written compactly: `N=#hex` for a palette entry.
fn parse(lines: &[&str]) -> Result<Palette, String> {
    let mut p = Palette { bg: hex(0), fg: hex(0xffffff), cursor: None, selection: None, accent: None, ansi: DARK_ANSI };
    let (mut has_bg, mut has_fg) = (false, false);
    for l in lines {
        let l = l.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let Some((k, v)) = l.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        let (k, v) =
            if k == "palette" { v.split_once('=').map_or((k, v), |(a, b)| (a.trim(), b.trim())) } else { (k, v) };
        if let Ok(i) = k.parse::<usize>() {
            if i < 16 {
                p.ansi[i] = parse_hex(v).ok_or_else(|| format!("bad colour {v}"))?;
            }
            continue;
        }
        let c = || parse_hex(v).ok_or_else(|| format!("bad colour {v}"));
        match k {
            "background" => (p.bg, has_bg) = (c()?, true),
            "foreground" => (p.fg, has_fg) = (c()?, true),
            "cursor-color" => p.cursor = Some(c()?),
            "selection-background" => p.selection = Some(c()?),
            "accent" => p.accent = Some(c()?),
            // Other Ghostty options (cursor-text, selection-foreground, …) aren't used.
            _ => {}
        }
    }
    if !(has_bg && has_fg) {
        return Err("needs background and foreground".into());
    }
    Ok(p)
}

/// `[colors]` keys for the 16 ANSI colours, in palette order.
const ANSI_NAMES: [&str; 16] = [
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "white",
    "bright_black",
    "bright_red",
    "bright_green",
    "bright_yellow",
    "bright_blue",
    "bright_magenta",
    "bright_cyan",
    "bright_white",
];

/// Every key `[colors]` takes.
pub fn color_keys() -> impl Iterator<Item = &'static str> {
    ["background", "foreground", "cursor", "selection", "accent"].into_iter().chain(ANSI_NAMES)
}

/// The theme `name` with the `[colors]` overrides on top. An unknown theme or a bad colour is
/// an error; the caller keeps the default then.
pub fn load(name: &str, colors: &BTreeMap<String, String>) -> Result<Theme, String> {
    let base = palette(name)?;
    if base.is_none() && colors.is_empty() {
        return Ok(dark());
    }
    let mut p = base.unwrap_or_else(dark_palette);
    for (k, v) in colors {
        let c = parse_hex(v).ok_or_else(|| format!("colors.{k}: not a #rrggbb colour: {v}"))?;
        match k.as_str() {
            "background" => p.bg = c,
            "foreground" => p.fg = c,
            "cursor" => p.cursor = Some(c),
            "selection" => p.selection = Some(c),
            "accent" => p.accent = Some(c),
            _ => match ANSI_NAMES.iter().position(|n| n == k) {
                Some(i) => p.ansi[i] = c,
                None => {
                    return Err(format!(
                        "colors.{k}: unknown colour (try {})",
                        color_keys().collect::<Vec<_>>().join(", ")
                    ))
                }
            },
        }
    }
    // pmux Dark with only ANSI colours changed keeps its own window colours.
    let d = dark_palette();
    if name == DEFAULT && p.bg == d.bg && p.fg == d.fg && p.accent.is_none() && p.selection.is_none() {
        let mut t = dark();
        t.ansi = p.ansi;
        t.cursor = p.cursor.unwrap_or(t.cursor);
        return Ok(t);
    }
    Ok(derive(&p))
}

fn dark_palette() -> Palette {
    Palette {
        bg: hex(0x1c1c20),
        fg: hex(0xdcdcde),
        cursor: Some(hex(0xd8d8d8)),
        selection: None,
        accent: None,
        ansi: DARK_ANSI,
    }
}

/// pmux Dark: hand-picked window colours.
pub fn dark() -> Theme {
    let accent = rgb(0x5b, 0x9b, 0xff);
    Theme {
        bg: rgb(0x1c, 0x1c, 0x20),
        sidebar: rgb(0x15, 0x15, 0x18),
        header_focus: rgb(0x27, 0x2a, 0x33),
        band: rgb(0x22, 0x22, 0x28),
        band_hover: rgb(0x2a, 0x2a, 0x31),
        border: rgb(0x2c, 0x2c, 0x32),
        text: rgb(0xe4, 0xe4, 0xe7),
        muted: rgb(0x8b, 0x8b, 0x94),
        faint: rgb(0x5c, 0x5c, 0x66),
        accent,
        on_accent: rgb(0xe4, 0xe4, 0xe7),
        hover: rgb(0x22, 0x22, 0x27),
        select: rgb(0x26, 0x33, 0x4a),
        select_term: rgb(0x3a, 0x4d, 0x70),
        menu_bg: rgb(0x20, 0x20, 0x25),
        danger: rgb(0xf0, 0x6a, 0x6a),
        behind: rgb(0xe0, 0x6c, 0x75),
        guide: rgb(0x2e, 0x2e, 0x35),
        guide_active: rgb(0x52, 0x52, 0x5e),
        drag_tint: alpha(accent, 0.12),
        current_line: rgb(0x22, 0x22, 0x27),
        // Zed One Dark's #74ade8 at 40%.
        match_bg: alpha(rgb(0x74, 0xad, 0xe8), 0.4),
        switch_off: rgb(0x3a, 0x3a, 0x42),
        syntax: Syntax {
            keyword: rgb(0xb4, 0x77, 0xcf),
            string: rgb(0xa1, 0xc1, 0x81),
            escape: rgb(0x87, 0x8e, 0x98),
            constant: rgb(0xbf, 0x95, 0x6a),
            comment: rgb(0x5d, 0x63, 0x6f),
            function: rgb(0x73, 0xad, 0xe9),
            kind: rgb(0x6e, 0xb4, 0xbf),
            property: rgb(0xd0, 0x72, 0x77),
            punctuation: rgb(0xb2, 0xb9, 0xc6),
        },
        ansi: DARK_ANSI,
        fg: hex(0xdcdcde),
        dim_fg: hex(0x9a9a9e),
        term_bg: hex(0x1c1c20),
        cursor: hex(0xd8d8d8),
    }
}

fn to_c(c: Rgb) -> C {
    rgb(c.r, c.g, c.b)
}

fn to_rgb(c: C) -> Rgb {
    let u = |v: f32| (v * 255.0).round() as u8;
    Rgb { r: u(c[0]), g: u(c[1]), b: u(c[2]) }
}

/// `a` → `b` by `t`.
fn mix(a: C, b: C, t: f32) -> C {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t, 1.0]
}

/// `c` at opacity `a`, premultiplied.
fn alpha(c: C, a: f32) -> C {
    [c[0] * a, c[1] * a, c[2] * a, a]
}

fn luma(c: C) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// Window colours mixed from a palette: steps from the background towards the foreground.
fn derive(p: &Palette) -> Theme {
    let (bg, fg) = (to_c(p.bg), to_c(p.fg));
    let dark = luma(bg) < 0.5;
    let at = |t: f32| mix(bg, fg, t);
    let accent = to_c(p.accent.unwrap_or(p.ansi[4]));
    let a = |i: usize| to_c(p.ansi[i]);
    let band = at(0.03);
    Theme {
        bg,
        // Dark themes sink the sidebar below the background; light ones shade it.
        sidebar: if dark { mix(bg, rgb(0, 0, 0), 0.25) } else { at(0.035) },
        header_focus: mix(band, accent, 0.1),
        band,
        band_hover: at(0.07),
        border: at(if dark { 0.08 } else { 0.12 }),
        text: fg,
        muted: at(0.55),
        faint: at(0.33),
        accent,
        on_accent: if luma(accent) > 0.6 { bg } else { rgb(0xff, 0xff, 0xff) },
        hover: at(if dark { 0.03 } else { 0.05 }),
        select: mix(bg, accent, if dark { 0.2 } else { 0.15 }),
        select_term: p.selection.map_or_else(|| mix(bg, accent, if dark { 0.37 } else { 0.25 }), to_c),
        menu_bg: if dark { at(0.02) } else { bg },
        danger: a(1),
        behind: a(1),
        guide: at(0.09),
        guide_active: at(0.27),
        drag_tint: alpha(accent, 0.12),
        current_line: at(if dark { 0.03 } else { 0.04 }),
        match_bg: alpha(accent, 0.35),
        switch_off: at(0.15),
        syntax: Syntax {
            keyword: a(5),
            string: a(2),
            escape: at(0.55),
            constant: a(3),
            comment: at(0.45),
            function: a(4),
            kind: a(6),
            property: a(1),
            punctuation: at(0.8),
        },
        ansi: p.ansi,
        fg: p.fg,
        dim_fg: to_rgb(mix(bg, fg, 0.66)),
        term_bg: p.bg,
        cursor: p.cursor.unwrap_or(p.fg),
    }
}

impl Theme {
    /// Terminal colour `i` (xterm 0–255 plus alacritty's named extras) when the app hasn't set it.
    pub fn color(&self, i: usize) -> Rgb {
        let dim = |c: Rgb| Rgb {
            r: (u16::from(c.r) * 2 / 3) as u8,
            g: (u16::from(c.g) * 2 / 3) as u8,
            b: (u16::from(c.b) * 2 / 3) as u8,
        };
        match i {
            0..=15 => self.ansi[i],
            16..=231 => {
                let n = i - 16;
                let v = |x: usize| if x == 0 { 0 } else { (55 + 40 * x) as u8 };
                Rgb { r: v(n / 36), g: v((n / 6) % 6), b: v(n % 6) }
            }
            232..=255 => {
                let v = (8 + 10 * (i - 232)) as u8;
                Rgb { r: v, g: v, b: v }
            }
            _ if i == NamedColor::Background as usize => self.term_bg,
            _ if i == NamedColor::Cursor as usize => self.cursor,
            _ if i == NamedColor::DimForeground as usize => self.dim_fg,
            _ if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&i) => {
                dim(self.ansi[i - NamedColor::DimBlack as usize])
            }
            _ => self.fg, // foreground, bright foreground
        }
    }
}

static CURRENT: AtomicPtr<Theme> = AtomicPtr::new(std::ptr::null_mut());

/// The theme in use.
pub fn get() -> &'static Theme {
    let p = CURRENT.load(Ordering::Acquire);
    if p.is_null() {
        set(dark());
        return get();
    }
    // SAFETY: `CURRENT` only ever holds pointers from `Box::leak` in `set`, never freed.
    unsafe { &*p }
}

/// Use `t` from now on. The old theme is leaked on purpose: frames in flight may still hold a
/// reference, and themes change only when the user picks one.
pub fn set(t: Theme) {
    CURRENT.store(Box::leak(Box::new(t)), Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_theme_loads() {
        for n in names().iter().filter(|n| *n == DEFAULT || BUILTIN.iter().any(|b| b.0 == *n)) {
            assert!(load(n, &BTreeMap::new()).is_ok(), "{n}");
        }
        assert!(load("No Such Theme", &BTreeMap::new()).is_err());
        assert!(load("../etc/passwd", &BTreeMap::new()).is_err());
    }

    #[test]
    fn ghostty_files_parse() {
        let p = parse(&[
            "# x",
            "background = 101010",
            "foreground = #eeeeee",
            "palette = 4=#0000ff",
            "palette = 99=#000000",
        ])
        .unwrap();
        assert_eq!(p.ansi[4], hex(0x0000ff));
        assert_eq!(p.bg, hex(0x101010));
        assert!(parse(&["background = #000000"]).is_err());
        assert!(parse(&["background = #000000", "foreground = nope"]).is_err());
    }

    #[test]
    fn overrides_apply_and_unknown_keys_fail() {
        let mut c = BTreeMap::new();
        c.insert("red".to_string(), "#ff0000".to_string());
        let t = load(DEFAULT, &c).unwrap();
        assert_eq!(t.ansi[1], hex(0xff0000));
        assert_eq!(t.sidebar, dark().sidebar, "ANSI-only overrides keep pmux Dark's window colours");
        c.insert("background".to_string(), "#ffffff".to_string());
        assert!(load(DEFAULT, &c).unwrap().bg == rgb(255, 255, 255));
        c.insert("nope".to_string(), "#ffffff".to_string());
        assert!(load(DEFAULT, &c).is_err());
    }

    #[test]
    fn dark_colors_match_the_old_defaults() {
        let t = dark();
        assert_eq!(t.color(0), hex(0x1c1c20));
        assert_eq!(t.color(NamedColor::Foreground as usize), hex(0xdcdcde));
        assert_eq!(t.color(NamedColor::DimForeground as usize), hex(0x9a9a9e));
    }
}
