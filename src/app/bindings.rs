//! Key bindings: chords (`cmd-shift-t`) → commands (`reopen_tab`), pmux's defaults overlaid with
//! `[keys]` and `[prefix_keys]` from `settings.toml`.
use crate::settings::Settings;
use std::collections::HashMap;
use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;

/// Something a shortcut does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmd {
    Split,
    NewTab,
    ReopenTab,
    Close,
    PrevTab,
    NextTab,
    /// Tab 1–9 (0-based here).
    Tab(u8),
    FocusPrev,
    FocusNext,
    PrevWorktree,
    NextWorktree,
    NextAttention,
    ToggleSidebar,
    ToggleAgents,
    ToggleJobs,
    ToggleFiles,
    ToggleGit,
    /// The Uncommitted Changes tab.
    Changes,
    FocusSidebar,
    GoToFile,
    FindInProject,
    Settings,
    Clear,
    Copy,
    Paste,
    FontBigger,
    FontSmaller,
    FontReset,
    Quit,
    /// Type the prefix key itself into the terminal (prefix keys only).
    SendPrefix,
    /// Unbound: the chord does nothing (and goes nowhere).
    None,
}

const NAMES: &[(&str, Cmd)] = &[
    ("split", Cmd::Split),
    ("new_tab", Cmd::NewTab),
    ("reopen_tab", Cmd::ReopenTab),
    ("close", Cmd::Close),
    ("prev_tab", Cmd::PrevTab),
    ("next_tab", Cmd::NextTab),
    ("focus_prev", Cmd::FocusPrev),
    ("focus_next", Cmd::FocusNext),
    ("prev_worktree", Cmd::PrevWorktree),
    ("next_worktree", Cmd::NextWorktree),
    ("next_attention", Cmd::NextAttention),
    ("toggle_sidebar", Cmd::ToggleSidebar),
    ("toggle_agents", Cmd::ToggleAgents),
    ("toggle_jobs", Cmd::ToggleJobs),
    ("toggle_files", Cmd::ToggleFiles),
    ("toggle_git", Cmd::ToggleGit),
    ("changes", Cmd::Changes),
    ("focus_sidebar", Cmd::FocusSidebar),
    ("go_to_file", Cmd::GoToFile),
    ("find_in_project", Cmd::FindInProject),
    ("settings", Cmd::Settings),
    ("clear", Cmd::Clear),
    ("copy", Cmd::Copy),
    ("paste", Cmd::Paste),
    ("font_bigger", Cmd::FontBigger),
    ("font_smaller", Cmd::FontSmaller),
    ("font_reset", Cmd::FontReset),
    ("quit", Cmd::Quit),
    ("send_prefix", Cmd::SendPrefix),
    ("none", Cmd::None),
];

fn cmd_named(s: &str) -> Option<Cmd> {
    let s = s.trim();
    if let Some(n) = s.strip_prefix("tab_").and_then(|n| n.parse::<u8>().ok()).filter(|n| (1..=9).contains(n)) {
        return Some(Cmd::Tab(n - 1));
    }
    NAMES.iter().find(|(n, _)| *n == s).map(|&(_, c)| c)
}

const CMD: u8 = 1;
const CTRL: u8 = 2;
const ALT: u8 = 4;
const SHIFT: u8 = 8;

/// A key with its modifiers.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Chord {
    mods: u8,
    key: K,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum K {
    /// Lowercase.
    Char(char),
    Named(NamedKey),
}

const KEY_NAMES: &[(&str, NamedKey)] = &[
    ("up", NamedKey::ArrowUp),
    ("down", NamedKey::ArrowDown),
    ("left", NamedKey::ArrowLeft),
    ("right", NamedKey::ArrowRight),
    ("tab", NamedKey::Tab),
    ("enter", NamedKey::Enter),
    ("escape", NamedKey::Escape),
    ("esc", NamedKey::Escape),
    ("backspace", NamedKey::Backspace),
    ("delete", NamedKey::Delete),
    ("space", NamedKey::Space),
    ("home", NamedKey::Home),
    ("end", NamedKey::End),
    ("pageup", NamedKey::PageUp),
    ("pagedown", NamedKey::PageDown),
    ("f1", NamedKey::F1),
    ("f2", NamedKey::F2),
    ("f3", NamedKey::F3),
    ("f4", NamedKey::F4),
    ("f5", NamedKey::F5),
    ("f6", NamedKey::F6),
    ("f7", NamedKey::F7),
    ("f8", NamedKey::F8),
    ("f9", NamedKey::F9),
    ("f10", NamedKey::F10),
    ("f11", NamedKey::F11),
    ("f12", NamedKey::F12),
];

/// Parse `cmd-shift-t`, `ctrl-a`, `cmd-up`, `|`, `cmd--` (minus).
pub fn parse_chord(s: &str) -> Result<Chord, String> {
    let bad = || format!("\"{s}\" isn't a key (try cmd-shift-t, ctrl-a, cmd-up)");
    let t = s.trim().to_lowercase();
    if t.is_empty() {
        return Err(bad());
    }
    let mut mods = 0;
    let mut rest = t.as_str();
    // Modifiers end at the last '-' that isn't the key itself (`cmd--` is cmd and minus).
    while let Some((m, r)) = rest.split_once('-').filter(|(_, r)| !r.is_empty()) {
        mods |= match m {
            "cmd" | "super" | "command" => CMD,
            "ctrl" | "control" => CTRL,
            "alt" | "opt" | "option" => ALT,
            "shift" => SHIFT,
            _ => return Err(bad()),
        };
        rest = r;
    }
    let key = if rest.chars().count() == 1 {
        K::Char(rest.chars().next().unwrap())
    } else {
        K::Named(KEY_NAMES.iter().find(|(n, _)| *n == rest).ok_or_else(bad)?.1)
    };
    Ok(Chord { mods, key })
}

fn mods_of(m: ModifiersState) -> u8 {
    (u8::from(m.super_key()) * CMD)
        | (u8::from(m.control_key()) * CTRL)
        | (u8::from(m.alt_key()) * ALT)
        | (u8::from(m.shift_key()) * SHIFT)
}

/// The chords a key press can match, best first: the key without modifiers plus every modifier
/// (`cmd-shift-[`), then the character it types without Shift (`cmd-{`), so either spelling works.
pub fn chords_of(k: &KeyEvent, m: ModifiersState) -> Vec<Chord> {
    let mods = mods_of(m);
    let mut v = Vec::with_capacity(2);
    match &k.logical_key {
        Key::Named(n) => {
            v.push(Chord { mods, key: K::Named(*n) });
            return v;
        }
        Key::Character(_) => {}
        _ => return v,
    }
    if let Key::Character(s) = k.key_without_modifiers() {
        if let Some(c) = s.chars().next() {
            v.push(Chord { mods, key: K::Char(c.to_lowercase().next().unwrap_or(c)) });
        }
    }
    if let Key::Character(s) = &k.logical_key {
        if let Some(c) = s.chars().next().filter(|c| !c.is_alphabetic() && !c.is_control()) {
            let c = Chord { mods: mods & !SHIFT, key: K::Char(c) };
            if !v.contains(&c) {
                v.push(c);
            }
        }
    }
    v
}

const DEFAULT_KEYS: &[(&str, &str)] = &[
    ("cmd-k", "clear"),
    ("cmd-c", "copy"),
    ("cmd-v", "paste"),
    ("cmd-p", "go_to_file"),
    ("cmd-,", "settings"),
    ("cmd-shift-f", "find_in_project"),
    ("cmd-d", "split"),
    ("cmd-t", "new_tab"),
    ("cmd-shift-t", "reopen_tab"),
    ("cmd-{", "prev_tab"),
    ("cmd-}", "next_tab"),
    ("ctrl-shift-tab", "prev_tab"),
    ("ctrl-tab", "next_tab"),
    ("cmd-1", "tab_1"),
    ("cmd-2", "tab_2"),
    ("cmd-3", "tab_3"),
    ("cmd-4", "tab_4"),
    ("cmd-5", "tab_5"),
    ("cmd-6", "tab_6"),
    ("cmd-7", "tab_7"),
    ("cmd-8", "tab_8"),
    ("cmd-9", "tab_9"),
    ("cmd-w", "close"),
    ("cmd-[", "focus_prev"),
    ("cmd-]", "focus_next"),
    ("cmd-b", "toggle_sidebar"),
    ("cmd-shift-a", "toggle_agents"),
    ("cmd-shift-j", "toggle_jobs"),
    ("cmd-shift-e", "toggle_files"),
    ("cmd-shift-g", "toggle_git"),
    ("cmd-alt-g", "changes"),
    ("cmd-e", "focus_sidebar"),
    ("cmd-n", "next_attention"),
    ("cmd-q", "quit"),
    ("cmd-=", "font_bigger"),
    ("cmd-+", "font_bigger"),
    ("cmd--", "font_smaller"),
    ("cmd-0", "font_reset"),
    ("cmd-down", "next_worktree"),
    ("cmd-up", "prev_worktree"),
];

const DEFAULT_PREFIX_KEYS: &[(&str, &str)] = &[
    ("|", "split"),
    ("%", "split"),
    ("\\", "split"),
    ("t", "new_tab"),
    ("1", "tab_1"),
    ("2", "tab_2"),
    ("3", "tab_3"),
    ("4", "tab_4"),
    ("5", "tab_5"),
    ("6", "tab_6"),
    ("7", "tab_7"),
    ("8", "tab_8"),
    ("9", "tab_9"),
    ("left", "focus_prev"),
    ("h", "focus_prev"),
    ("right", "focus_next"),
    ("l", "focus_next"),
    ("x", "close"),
    ("tab", "focus_sidebar"),
    ("s", "focus_sidebar"),
    ("f", "toggle_files"),
    ("g", "toggle_git"),
    ("b", "toggle_sidebar"),
    ("a", "toggle_agents"),
    ("down", "next_worktree"),
    ("j", "next_worktree"),
    ("up", "prev_worktree"),
    ("k", "prev_worktree"),
    ("n", "next_attention"),
    ("c", "clear"),
    ("q", "quit"),
];

/// The bindings in use.
pub struct Bindings {
    keys: HashMap<Chord, Cmd>,
    pub prefix: Chord,
    prefix_keys: HashMap<Chord, Cmd>,
}

impl Default for Bindings {
    fn default() -> Self {
        Bindings::new(&Settings::default()).0
    }
}

fn table(
    defaults: &[(&str, &str)],
    user: &std::collections::BTreeMap<String, String>,
    section: &str,
    needs_mod: bool,
    errs: &mut Vec<String>,
) -> HashMap<Chord, Cmd> {
    let mut m: HashMap<Chord, Cmd> =
        defaults.iter().map(|(k, c)| (parse_chord(k).expect("default chords parse"), cmd_named(c).unwrap())).collect();
    for (k, c) in user {
        let chord = match parse_chord(k) {
            Ok(ch) => ch,
            Err(e) => {
                errs.push(format!("{section}: {e}"));
                continue;
            }
        };
        // A plain key bound globally would stop it reaching terminals.
        if needs_mod && chord.mods & (CMD | CTRL | ALT) == 0 && !matches!(chord.key, K::Named(n) if is_fkey(n)) {
            errs.push(format!("{section}: \"{k}\" needs cmd, ctrl or alt"));
            continue;
        }
        match cmd_named(c) {
            Some(Cmd::SendPrefix) if needs_mod => {
                errs.push(format!("{section}: send_prefix only works in [prefix_keys]"));
            }
            Some(cmd) => {
                m.insert(chord, cmd);
            }
            None => errs.push(format!("{section}: unknown command \"{c}\"")),
        }
    }
    m
}

fn is_fkey(n: NamedKey) -> bool {
    KEY_NAMES.iter().any(|(s, k)| *k == n && s.starts_with('f') && s.len() > 1 && s[1..].parse::<u8>().is_ok())
}

impl Bindings {
    /// The bindings `s` asks for, and what was wrong with it (those entries are skipped).
    pub fn new(s: &Settings) -> (Self, Vec<String>) {
        let mut errs = Vec::new();
        let keys = table(DEFAULT_KEYS, &s.keys, "keys", true, &mut errs);
        let prefix_keys = table(DEFAULT_PREFIX_KEYS, &s.prefix_keys, "prefix_keys", false, &mut errs);
        let prefix = match parse_chord(&s.prefix) {
            Ok(c) if c.mods & (CMD | CTRL | ALT) != 0 => c,
            Ok(_) => {
                errs.push(format!("prefix: \"{}\" needs cmd, ctrl or alt", s.prefix));
                parse_chord("ctrl-a").unwrap()
            }
            Err(e) => {
                errs.push(format!("prefix: {e}"));
                parse_chord("ctrl-a").unwrap()
            }
        };
        (Bindings { keys, prefix, prefix_keys }, errs)
    }

    /// The command a key press runs.
    pub fn key(&self, chords: &[Chord]) -> Option<Cmd> {
        chords.iter().find_map(|c| self.keys.get(c).copied())
    }

    /// The command a key after the prefix runs.
    pub fn prefix_key(&self, chords: &[Chord]) -> Option<Cmd> {
        chords.iter().find_map(|c| self.prefix_keys.get(c).copied())
    }

    pub fn is_prefix(&self, chords: &[Chord]) -> bool {
        chords.contains(&self.prefix)
    }
}

/// Prefix keys the settings tab offers.
pub const PREFIXES: &[&str] = &["ctrl-a", "ctrl-b", "ctrl-space", "ctrl-s", "ctrl-q", "ctrl-]"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords_parse() {
        assert_eq!(parse_chord("Cmd-Shift-T").unwrap(), Chord { mods: CMD | SHIFT, key: K::Char('t') });
        assert_eq!(parse_chord("cmd--").unwrap(), Chord { mods: CMD, key: K::Char('-') });
        assert_eq!(parse_chord("-").unwrap(), Chord { mods: 0, key: K::Char('-') });
        assert_eq!(parse_chord("ctrl-up").unwrap(), Chord { mods: CTRL, key: K::Named(NamedKey::ArrowUp) });
        assert!(parse_chord("hyper-x").is_err());
        assert!(parse_chord("cmd-nope").is_err());
        assert!(parse_chord("").is_err());
    }

    #[test]
    fn user_keys_override_and_bad_ones_are_reported() {
        let mut s = Settings::default();
        s.keys.insert("cmd-d".into(), "none".into());
        s.keys.insert("cmd-shift-d".into(), "split".into());
        s.keys.insert("j".into(), "split".into());
        s.keys.insert("cmd-x".into(), "explode".into());
        s.prefix_keys.insert("v".into(), "split".into());
        let (b, errs) = Bindings::new(&s);
        assert_eq!(b.key(&[parse_chord("cmd-d").unwrap()]), Some(Cmd::None));
        assert_eq!(b.key(&[parse_chord("cmd-shift-d").unwrap()]), Some(Cmd::Split));
        assert_eq!(b.key(&[parse_chord("cmd-5").unwrap()]), Some(Cmd::Tab(4)));
        assert_eq!(b.prefix_key(&[parse_chord("v").unwrap()]), Some(Cmd::Split));
        assert_eq!(errs.len(), 2, "{errs:?}");
        s.prefix = "x".into();
        assert_eq!(Bindings::new(&s).0.prefix, parse_chord("ctrl-a").unwrap());
    }

    #[test]
    fn every_default_parses() {
        let (_, errs) = Bindings::new(&Settings::default());
        assert!(errs.is_empty());
        for p in PREFIXES {
            assert!(parse_chord(p).is_ok(), "{p}");
        }
    }
}
