//! User settings, in `~/.config/pmux/settings.toml`. pmux → Settings… (⌘,) opens the settings tab
//! (`app::settings_ui`), which writes the file; the file can also be edited by hand, and saving it
//! applies the changes.
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Colour theme, by name (`crate::theme`).
    pub theme: String,
    /// Single colours over the theme: `background`, `red`, `accent`, … (`theme::color_keys`).
    pub colors: BTreeMap<String, String>,
    /// Terminal and editor font family; empty = the system's monospace font.
    pub font_family: String,
    /// Terminal and editor font size, in points.
    pub font_size: f32,
    /// Font family of the panels, tabs and menus; empty = the terminal font (`font_family`, scaled with `font_size`).
    pub ui_font_family: String,
    /// Keyboard shortcut hints on the right of the status bar.
    pub shortcut_hints: bool,
    /// macOS notifications when an agent needs you or finishes while you look elsewhere.
    pub notifications: bool,
    /// The tmux-style prefix key.
    pub prefix: String,
    /// Shortcuts: chord (`cmd-d`) → command (`split`), or `none` to free the chord.
    pub keys: BTreeMap<String, String>,
    /// Keys after the prefix: `h` → `focus_prev`, …
    pub prefix_keys: BTreeMap<String, String>,
}

pub const FONT_SIZE: f32 = 15.0;
pub const FONT_SIZES: (f32, f32) = (8.0, 32.0);

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: crate::theme::DEFAULT.into(),
            colors: BTreeMap::new(),
            font_family: String::new(),
            font_size: FONT_SIZE,
            ui_font_family: String::new(),
            shortcut_hints: false,
            notifications: true,
            prefix: "ctrl-a".into(),
            keys: BTreeMap::new(),
            prefix_keys: BTreeMap::new(),
        }
    }
}

/// How a setting is shown and changed in the settings tab.
pub enum Kind {
    /// A switch.
    Bool(fn(&Settings) -> bool),
    /// A number with − and + buttons.
    Number { get: fn(&Settings) -> f32, min: f32, max: f32, step: f32 },
    /// One of a list of names (themes, fonts), picked from a popup.
    Pick(fn(&Settings) -> &str),
}

/// One setting as the settings tab shows it.
pub struct Field {
    /// Its key in `settings.toml`.
    pub key: &'static str,
    /// The heading it's listed under.
    pub section: &'static str,
    pub title: &'static str,
    pub desc: &'static str,
    pub kind: Kind,
}

/// Every setting, in the order the settings tab lists them (grouped by section).
pub const FIELDS: &[Field] = &[
    Field {
        key: "theme",
        section: "Appearance",
        title: "Theme",
        desc: "Colours of terminals and the window. Ghostty themes work too.",
        kind: Kind::Pick(|s| &s.theme),
    },
    Field {
        key: "font_family",
        section: "Appearance",
        title: "Terminal Font",
        desc: "Font of terminals and editors.",
        kind: Kind::Pick(|s| &s.font_family),
    },
    Field {
        key: "font_size",
        section: "Appearance",
        title: "Terminal Font Size",
        desc: "In points. ⌘= and ⌘- change it for now; ⌘0 goes back to this.",
        kind: Kind::Number { get: |s| s.font_size, min: FONT_SIZES.0, max: FONT_SIZES.1, step: 1.0 },
    },
    Field {
        key: "ui_font_family",
        section: "Appearance",
        title: "UI Font",
        desc: "Font of the panels, tabs and menus. Follows the terminal font and its size unless set.",
        kind: Kind::Pick(|s| &s.ui_font_family),
    },
    Field {
        key: "shortcut_hints",
        section: "Appearance",
        title: "Shortcut Hints",
        desc: "Show keyboard shortcut hints on the right of the status bar.",
        kind: Kind::Bool(|s| s.shortcut_hints),
    },
    Field {
        key: "prefix",
        section: "Keyboard",
        title: "Prefix Key",
        desc: "Starts a tmux-style shortcut. Rebind any shortcut under [keys] in settings.toml.",
        kind: Kind::Pick(|s| &s.prefix),
    },
    Field {
        key: "notifications",
        section: "Notifications",
        title: "Agent Notifications",
        desc: "Notify when an agent needs you or finishes while you look elsewhere.",
        kind: Kind::Bool(|s| s.notifications),
    },
];

/// The sections of `FIELDS`, in order.
pub fn sections() -> Vec<&'static str> {
    let mut v: Vec<&str> = Vec::new();
    for f in FIELDS {
        if !v.contains(&f.section) {
            v.push(f.section);
        }
    }
    v
}

/// Written when the file doesn't exist yet: every setting, commented out at its default.
const TEMPLATE: &str = r##"# pmux settings. Save to apply.

# Colour theme: "pmux Dark", "pmux Light", "Catppuccin Mocha", "Tokyo Night", …, or any
# Ghostty theme (from ~/.config/pmux/themes, ~/.config/ghostty/themes or Ghostty itself).
# theme = "pmux Dark"

# Terminal and editor font, and its size in points ("" = the system's monospace font).
# font_family = ""
# font_size = 15

# Font of the panels, tabs and menus ("" = font_family, at font_size).
# ui_font_family = ""

# Show keyboard shortcut hints in the status bar.
# shortcut_hints = false

# Notify when an agent needs you or finishes while you look elsewhere.
# notifications = true

# The tmux-style prefix key.
# prefix = "ctrl-a"

# Single colours over the theme, as "#rrggbb": background, foreground, cursor, selection,
# accent, black, red, green, yellow, blue, magenta, cyan, white, bright_black … bright_white.
[colors]
# background = "#1c1c20"

# Shortcuts: "chord" = "command". Modifiers: cmd, ctrl, alt, shift. Keys: a letter, digit or
# symbol, up, down, left, right, tab, enter, escape, backspace, space, f1 … f12.
# "none" frees a chord. Commands: split, new_tab, reopen_tab, close, prev_tab, next_tab,
# tab_1 … tab_9, focus_prev, focus_next, prev_worktree, next_worktree, next_attention,
# toggle_sidebar, toggle_agents, toggle_files, focus_sidebar, go_to_file, find_in_project,
# settings, clear, copy, paste, font_bigger, font_smaller, font_reset, quit.
[keys]
# "cmd-d" = "split"
# "cmd-shift-d" = "none"

# Keys after the prefix: the same commands, plus send_prefix.
[prefix_keys]
# "v" = "split"
"##;

pub fn path() -> PathBuf {
    crate::config::home().join(".config/pmux/settings.toml")
}

/// The saved settings (defaults when there is no file), or why the file can't be used.
pub fn load() -> Result<Settings, String> {
    match fs::read_to_string(path()) {
        Ok(s) => parse(&s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(e) => Err(format!("settings.toml: {e}")),
    }
}

fn parse(s: &str) -> Result<Settings, String> {
    toml::from_str(s).map_err(|e| format!("settings.toml: {}", e.message()))
}

/// The settings file, created from the template first if missing.
pub fn ensure() -> PathBuf {
    let p = path();
    if !p.exists() {
        let _ = fs::create_dir_all(p.parent().unwrap());
        let _ = fs::write(&p, TEMPLATE);
    }
    p
}

/// A string as a TOML value (quoted and escaped).
pub fn quote(s: &str) -> String {
    toml::Value::String(s.into()).to_string()
}

/// Set `key = value` in the settings file, keeping its comments and other lines: the key's line
/// (or its commented-out default) is replaced, else the line is added. Refuses when the result
/// wouldn't parse, so a broken file is never made worse.
pub fn write(key: &str, value: &str) -> Result<(), String> {
    let p = ensure();
    let old = fs::read_to_string(&p).map_err(|e| format!("settings.toml: {e}"))?;
    let new = with_value(&old, key, value);
    parse(&new)?;
    let tmp = p.with_extension("toml.tmp");
    fs::write(&tmp, new).and_then(|()| fs::rename(&tmp, &p)).map_err(|e| format!("settings.toml: {e}"))
}

/// `src` with `key` set to `value` (see `write`).
fn with_value(src: &str, key: &str, value: &str) -> String {
    let is_key = |l: &str, commented: bool| {
        let mut t = l.trim_start();
        if commented {
            let Some(r) = t.strip_prefix('#') else { return false };
            t = r.trim_start();
        }
        t.strip_prefix(key).is_some_and(|r| r.trim_start().starts_with('='))
    };
    let line = format!("{key} = {value}");
    let lines: Vec<&str> = src.lines().collect();
    // Top-level keys live before the first [table].
    let top = lines.iter().position(|l| l.trim_start().starts_with('[')).unwrap_or(lines.len());
    let at = lines[..top]
        .iter()
        .position(|l| is_key(l, false))
        .or_else(|| lines[..top].iter().position(|l| is_key(l, true)));
    let mut out: Vec<String> = lines.iter().map(|l| (*l).to_string()).collect();
    match at {
        Some(i) => out[i] = line,
        None => out.insert(top, line),
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_value_replaces_the_key_or_its_commented_default() {
        let once = with_value(TEMPLATE, "shortcut_hints", "true");
        assert!(once.contains("\nshortcut_hints = true\n"));
        assert!(once.contains("# Show keyboard shortcut hints"));
        let twice = with_value(&once, "shortcut_hints", "false");
        assert_eq!(twice.matches("shortcut_hints =").count(), 1);
        assert!(parse(&twice).is_ok_and(|s| !s.shortcut_hints));
        assert_eq!(with_value("", "notifications", "false"), "notifications = false\n");
        assert_eq!(
            with_value("notifications_x = 1\n", "notifications", "true"),
            "notifications_x = 1\nnotifications = true\n"
        );
        // A key that isn't in the file goes before the first table.
        let t = with_value("a = 1\n[keys]\n", "notifications", "false");
        assert_eq!(t, "a = 1\nnotifications = false\n[keys]\n");
    }

    #[test]
    fn template_parses_to_the_defaults() {
        let s = parse(TEMPLATE).unwrap();
        assert_eq!(s.theme, Settings::default().theme);
        assert!(s.keys.is_empty() && s.colors.is_empty() && s.prefix_keys.is_empty());
        let w = with_value(TEMPLATE, "font_size", "18");
        assert!(parse(&w).is_ok_and(|s| s.font_size == 18.0));
        let w = with_value(TEMPLATE, "theme", &quote("Nord"));
        assert!(parse(&w).is_ok_and(|s| s.theme == "Nord"));
    }

    #[test]
    fn every_field_round_trips() {
        let d = Settings::default();
        for f in FIELDS {
            let ok = match f.kind {
                Kind::Bool(get) => {
                    let v = !get(&d);
                    parse(&format!("{} = {v}", f.key)).is_ok_and(|s| get(&s) == v)
                }
                Kind::Number { get, max, .. } => parse(&format!("{} = {max}", f.key)).is_ok_and(|s| get(&s) == max),
                Kind::Pick(get) => {
                    parse(&format!("{} = {}", f.key, quote("x \"y\""))).is_ok_and(|s| get(&s) == "x \"y\"")
                }
            };
            assert!(ok, "{}", f.key);
        }
    }
}
