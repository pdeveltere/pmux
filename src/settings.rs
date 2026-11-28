//! User settings, in `~/.config/pmux/settings.toml`. pmux → Settings… (⌘,) opens the settings tab
//! (`app::settings_ui`), which writes the file; the file can also be edited by hand, and saving it
//! applies the changes.
use serde::Deserialize;
use std::fs;
use std::path::PathBuf;

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Keyboard shortcut hints on the right of the status bar.
    pub shortcut_hints: bool,
    /// macOS notifications when an agent needs you or finishes while you look elsewhere.
    pub notifications: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { shortcut_hints: false, notifications: true }
    }
}

/// One setting as the settings tab shows it.
pub struct Field {
    /// Its key in `settings.toml`.
    pub key: &'static str,
    /// The heading it's listed under.
    pub section: &'static str,
    pub title: &'static str,
    pub desc: &'static str,
    pub get: fn(&Settings) -> bool,
}

/// Every setting, in the order the settings tab lists them (grouped by section).
pub const FIELDS: &[Field] = &[
    Field {
        key: "shortcut_hints",
        section: "Appearance",
        title: "Shortcut Hints",
        desc: "Show keyboard shortcut hints on the right of the status bar.",
        get: |s| s.shortcut_hints,
    },
    Field {
        key: "notifications",
        section: "Notifications",
        title: "Agent Notifications",
        desc: "Notify when an agent needs you or finishes while you look elsewhere.",
        get: |s| s.notifications,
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
const TEMPLATE: &str = "# pmux settings. Save to apply.

# Show keyboard shortcut hints in the status bar.
# shortcut_hints = false

# Notify when an agent needs you or finishes while you look elsewhere.
# notifications = true
";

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
        assert_eq!(with_value(TEMPLATE, "notifications", "false").lines().last(), Some("notifications = false"));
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
    }

    #[test]
    fn every_field_round_trips() {
        for f in FIELDS {
            let v = !(f.get)(&Settings::default());
            assert!(parse(&format!("{} = {v}", f.key)).is_ok_and(|p| (f.get)(&p) == v), "{}", f.key);
        }
    }
}
