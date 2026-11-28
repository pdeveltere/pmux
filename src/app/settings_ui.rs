//! The settings tab (⌘,), like Zed's settings editor: a search field and the sections on the
//! left, every setting with its description and a switch on the right. Switching one writes
//! `settings.toml` (see `crate::settings::write`) and applies it.
use super::{App, Focus, R};
use crate::input;
use crate::settings::{self, FIELDS};
use crate::term::Vt;
use winit::event::KeyEvent;
use winit::keyboard::{ModifiersState, NamedKey};

/// A settings tab's state.
#[derive(Default)]
pub struct SettingsTab {
    /// Filters the settings by title, description, key and section.
    pub query: String,
    /// Selected setting: index into the shown fields.
    pub sel: usize,
    /// Content scrolled by this many pixels.
    pub top: f32,
}

impl SettingsTab {
    /// Indices into `FIELDS` of the settings the query matches, in order.
    pub fn shown(&self) -> Vec<usize> {
        let q = self.query.trim().to_lowercase();
        (0..FIELDS.len())
            .filter(|&i| {
                let f = &FIELDS[i];
                q.is_empty()
                    || [f.title, f.desc, f.key, f.section].iter().any(|s| s.to_lowercase().contains(&q))
                    || f.key.replace('_', " ").contains(&q)
            })
            .collect()
    }
}

/// One line of the settings list.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Section(&'static str),
    /// Index into `FIELDS`.
    Field(usize),
}

/// Where a settings tab's parts go inside its pane body.
pub struct SettingsGeom {
    /// The left column.
    pub nav: R,
    pub search: R,
    /// The section links under the search field.
    pub sections: Vec<(&'static str, R)>,
    /// "Edit in settings.toml", at the bottom of the left column.
    pub edit: R,
    /// The scrolled list on the right.
    pub content: R,
    /// The page title, scrolled with the list.
    pub title: R,
    /// The list's lines (scrolled; may lie outside `content`).
    pub items: Vec<(Item, R)>,
    /// Height of everything in the list, for the scroll limit.
    pub total: f32,
}

impl SettingsGeom {
    /// A setting's switch, at the right of its row.
    pub fn switch(&self, app: &App, row: R) -> R {
        let (w, h) = (app.px(32.0), app.px(18.0));
        R { x: row.x + row.w - w, y: row.y + ((row.h - h) / 2.0).round(), w, h }
    }
}

impl App {
    pub fn settings_geom(&self, body: R, t: &SettingsTab) -> SettingsGeom {
        let pad = self.px(12.0);
        let nav = R { w: self.px(220.0).min((body.w * 0.35).round()), ..body };
        let search = R { x: nav.x + pad, y: nav.y + pad, w: nav.w - 2.0 * pad, h: self.px(30.0) };
        let row_h = self.px(28.0);
        let sections = settings::sections()
            .into_iter()
            .enumerate()
            .map(|(k, s)| (s, R { y: search.y + search.h + pad + k as f32 * row_h, h: row_h, ..search }))
            .collect();
        let edit = R { y: nav.y + nav.h - pad - self.px(30.0), h: self.px(30.0), ..search };

        let content = R { x: nav.x + nav.w, w: (body.w - nav.w).max(0.0), ..body };
        let side = self.px(32.0);
        let w = (content.w - 2.0 * side).min(self.px(720.0)).max(0.0);
        let x = content.x + side;
        let y0 = content.y + self.px(20.0) - t.top;
        let title = R { x, y: y0, w, h: self.px(36.0) };
        let mut y = title.y + title.h;
        let mut items = Vec::new();
        let mut last = None;
        for i in t.shown() {
            let s = FIELDS[i].section;
            if last != Some(s) {
                last = Some(s);
                let h = self.px(44.0);
                items.push((Item::Section(s), R { x, y, w, h }));
                y += h;
            }
            let h = self.px(64.0);
            items.push((Item::Field(i), R { x, y, w, h }));
            y += h;
        }
        let total = y + t.top - content.y + self.px(20.0);
        SettingsGeom { nav, search, sections, edit, content, title, items, total }
    }

    /// ⌘,: the current worktree's settings tab, opened if there's none.
    pub(super) fn open_settings(&mut self) {
        let Some(view) = self.current.clone() else { return self.say("open a worktree first") };
        let existing = self.panes_in(&view).into_iter().find(|id| self.panes[id].settings.is_some());
        let id = existing.unwrap_or_else(|| {
            let id = self.next_id;
            self.next_id += 1;
            let mut pane = super::Pane::new(id, &view, Vt::new(2, 1), None, None, (0, 0));
            pane.settings = Some(SettingsTab::default());
            self.insert_pane(pane, &view, true);
            self.apply_layout();
            id
        });
        if let Some(v) = self.views.get_mut(&view) {
            v.reveal(id);
        }
        self.focus_panes();
        // Pick up edits made by hand outside pmux.
        self.reload_settings();
    }

    fn settings_mut(&mut self, id: u32) -> Option<&mut SettingsTab> {
        self.panes.get_mut(&id)?.settings.as_mut()
    }

    /// The focused settings tab, when the panes have the keyboard.
    pub fn focused_settings(&self) -> Option<u32> {
        self.focused()
            .filter(|id| self.focus == Focus::Panes && self.panes.get(id).is_some_and(|p| p.settings.is_some()))
    }

    fn settings_body(&self, id: u32) -> Option<R> {
        self.layout().into_iter().find(|p| p.id == id).map(|p| p.body)
    }

    /// Flip setting `FIELDS[i]`: write it to the file, then apply the file.
    fn settings_flip(&mut self, i: usize) {
        let f = &FIELDS[i];
        let v = !(f.get)(&self.settings);
        match settings::write(f.key, if v { "true" } else { "false" }) {
            Ok(()) => {
                self.reload_settings();
            }
            Err(e) => self.say(e),
        }
    }

    /// Scroll so the selected setting is in view.
    fn settings_reveal(&mut self, id: u32) {
        let Some(body) = self.settings_body(id) else { return };
        let Some(t) = self.panes.get(&id).and_then(|p| p.settings.as_ref()) else { return };
        let g = self.settings_geom(body, t);
        let shown = t.shown();
        let Some(&i) = shown.get(t.sel) else { return };
        let Some(&(_, r)) = g.items.iter().find(|(it, _)| *it == Item::Field(i)) else { return };
        let (lo, hi) = (g.content.y, g.content.y + g.content.h);
        // The first setting of a section brings its heading along.
        let first = g
            .items
            .iter()
            .position(|(it, _)| *it == Item::Field(i))
            .is_some_and(|k| k > 0 && matches!(g.items[k - 1].0, Item::Section(_)));
        let want_top = if first { r.y - self.px(44.0) } else { r.y };
        let delta = if t.sel == 0 {
            -t.top
        } else if want_top < lo {
            want_top - lo
        } else if r.y + r.h > hi {
            r.y + r.h - hi
        } else {
            0.0
        };
        let max = (g.total - g.content.h).max(0.0);
        if let Some(t) = self.settings_mut(id) {
            t.top = (t.top + delta).clamp(0.0, max);
        }
    }

    fn settings_query_changed(&mut self, id: u32) {
        if let Some(t) = self.settings_mut(id) {
            t.sel = 0;
            t.top = 0.0;
        }
    }

    /// A key without ⌘ for the focused settings tab: typing searches, ↑↓ select, Enter switches.
    pub(super) fn settings_tab_key(&mut self, id: u32, k: &KeyEvent) {
        let (alt, ctrl, shift) = (self.mods.alt_key(), self.mods.control_key(), self.mods.shift_key());
        let cn = ctrl.then(|| input::base_char(k, ModifiersState::empty())).flatten();
        if input::named(k) == Some(NamedKey::Enter) {
            let i = self.panes.get(&id).and_then(|p| p.settings.as_ref()).and_then(|t| t.shown().get(t.sel).copied());
            if let Some(i) = i {
                self.settings_flip(i);
            }
            return;
        }
        let Some(t) = self.settings_mut(id) else { return };
        let n = t.shown().len();
        match (input::named(k), cn) {
            (Some(NamedKey::ArrowDown), _) | (_, Some('n')) => t.sel = (t.sel + 1).min(n.saturating_sub(1)),
            (Some(NamedKey::ArrowUp), _) | (_, Some('p')) => t.sel = t.sel.saturating_sub(1),
            (Some(NamedKey::Tab), _) => {
                // The next (previous) section's first setting.
                let shown = t.shown();
                let sec = |k: usize| shown.get(k).map(|&i| FIELDS[i].section);
                let cur = sec(t.sel);
                let mut k = t.sel;
                if shift {
                    while k > 0 && sec(k) == cur {
                        k -= 1;
                    }
                    let s = sec(k);
                    while k > 0 && sec(k - 1) == s {
                        k -= 1;
                    }
                } else {
                    while k + 1 < n && sec(k) == cur {
                        k += 1;
                    }
                }
                t.sel = k;
            }
            (Some(NamedKey::Escape), _) => {
                if t.query.is_empty() {
                    return;
                }
                t.query.clear();
                return self.settings_query_changed(id);
            }
            (Some(NamedKey::Backspace), _) => {
                let q = &mut t.query;
                if alt {
                    let e = q.trim_end_matches(|c: char| !c.is_alphanumeric() && c != '_').len();
                    q.truncate(q[..e].trim_end_matches(|c: char| c.is_alphanumeric() || c == '_').len());
                } else {
                    q.pop();
                }
                return self.settings_query_changed(id);
            }
            _ if ctrl => return,
            _ => {
                let Some(s) = &k.text else { return };
                t.query.extend(s.chars().filter(|c| !c.is_control()));
                return self.settings_query_changed(id);
            }
        }
        self.settings_reveal(id);
    }

    /// ⌘ shortcuts of a focused settings tab. Returns false for the app's own.
    pub(super) fn settings_cmd_key(&mut self, k: &KeyEvent) -> bool {
        let Some(id) = self.focused_settings() else { return false };
        match (input::named(k), input::base_char(k, ModifiersState::empty())) {
            (Some(NamedKey::Backspace), _) => {
                if let Some(t) = self.settings_mut(id) {
                    t.query.clear();
                }
                self.settings_query_changed(id);
            }
            (_, Some('c')) => {
                if let Some(t) = self.panes.get(&id).and_then(|p| p.settings.as_ref()) {
                    crate::platform::clipboard_set(&t.query);
                }
            }
            _ => return false,
        }
        true
    }

    pub(super) fn settings_paste(&mut self, id: u32, s: &str) {
        if let Some(t) = self.settings_mut(id) {
            t.query.push_str(s.lines().next().unwrap_or(""));
        }
        self.settings_query_changed(id);
    }

    // ---- mouse ----

    pub(super) fn settings_press(&mut self, id: u32, x: f32, y: f32) {
        let Some(body) = self.settings_body(id) else { return };
        let Some(t) = self.panes.get(&id).and_then(|p| p.settings.as_ref()) else { return };
        let g = self.settings_geom(body, t);
        if g.edit.contains(x, y) {
            return self.open_file(&settings::ensure());
        }
        if let Some(&(s, _)) = g.sections.iter().find(|(_, r)| r.contains(x, y)) {
            // Jump to the section: select its first setting, its heading at the top.
            let shown = t.shown();
            let Some(k) = shown.iter().position(|&i| FIELDS[i].section == s) else { return };
            let Some(&(_, hr)) = g.items.iter().find(|(it, _)| *it == Item::Section(s)) else { return };
            let max = (g.total - g.content.h).max(0.0);
            let to = if k == 0 { 0.0 } else { (t.top + hr.y - g.content.y - self.px(8.0)).clamp(0.0, max) };
            if let Some(t) = self.settings_mut(id) {
                t.sel = k;
                t.top = to;
            }
            return;
        }
        if !g.content.contains(x, y) {
            return;
        }
        let shown = t.shown();
        let hit = g.items.iter().find_map(|&(it, r)| match it {
            Item::Field(i) if r.contains(x, y) => Some(i),
            _ => None,
        });
        let Some(i) = hit else { return };
        if let Some(t) = self.settings_mut(id) {
            t.sel = shown.iter().position(|&j| j == i).unwrap_or(0);
        }
        self.settings_flip(i);
    }

    /// Wheel over a settings tab: `n` lines, positive = up.
    pub(super) fn settings_wheel(&mut self, id: u32, n: i32) {
        let Some(body) = self.settings_body(id) else { return };
        let Some(t) = self.panes.get(&id).and_then(|p| p.settings.as_ref()) else { return };
        let g = self.settings_geom(body, t);
        let max = (g.total - g.content.h).max(0.0);
        let step = self.px(40.0);
        if let Some(t) = self.settings_mut(id) {
            t.top = (t.top - n as f32 * step).clamp(0.0, max);
        }
    }
}
