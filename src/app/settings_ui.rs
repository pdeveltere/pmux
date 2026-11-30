//! The settings tab (⌘,), like Zed's settings editor: a search field and the sections on the
//! left, every setting with its description and a switch on the right. Switching one writes
//! `settings.toml` (see `crate::settings::write`) and applies it.
use super::{App, Focus, R};
use crate::field::{self, Edit};
use crate::settings::{self, Kind, FIELDS};
use crate::term::Vt;
use crate::{input, list};
use winit::event::KeyEvent;
use winit::keyboard::NamedKey;

/// Height of a setting's row, logical px.
const ROW_H: f32 = 64.0;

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

/// What a point in a settings tab is over.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SettingsHit {
    Search,
    /// "Edit in settings.toml".
    Edit,
    /// A section link in the left column.
    Section(&'static str),
    /// Index into `FIELDS`: a switch or picker row, which a click activates.
    Activate(usize),
    /// A number row outside its stepper buttons: a click only selects it.
    Select(usize),
    /// A stepper button: `FIELDS` index and direction.
    Step(usize, f32),
}

impl SettingsHit {
    /// Whether clicking here does something (a pointer cursor) rather than just selecting.
    pub fn clickable(self) -> bool {
        !matches!(self, SettingsHit::Search | SettingsHit::Select(_))
    }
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

/// What the picker shows for an empty font setting `key`. An empty UI font follows the
/// terminal font (the system font while that's the default too); see `font_choice`.
pub fn default_font(key: &str) -> &'static str {
    if key == "ui_font_family" {
        "Same as terminal font"
    } else {
        "Default"
    }
}

/// The macOS UI font's family, listed right under "Same as terminal font".
const SYSTEM_FONT: &str = "System Font";

impl SettingsGeom {
    /// A setting's control (switch, stepper or picker button), at the right of its row.
    pub fn control(&self, app: &App, row: R, kind: &Kind) -> R {
        let (w, h) = match kind {
            Kind::Bool(_) => (app.px(32.0), app.px(18.0)),
            Kind::Number { .. } => (app.px(108.0), app.px(28.0)),
            Kind::Pick(_) => (app.px(240.0).min(row.w * 0.5), app.px(28.0)),
        };
        R { x: row.x + row.w - w, y: row.y + ((row.h - h) / 2.0).round(), w, h }
    }
}

/// A stepper's − and + buttons.
pub fn stepper_buttons(app: &App, c: R) -> (R, R) {
    let b = app.px(28.0);
    (R { w: b, ..c }, R { x: c.x + c.w - b, w: b, ..c })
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
            let h = self.px(ROW_H);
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

    /// Write `key = value` (a TOML value) to the file, then apply the file.
    fn settings_set(&mut self, key: &str, value: &str) {
        match settings::write(key, value) {
            Ok(()) => {
                self.reload_settings();
            }
            Err(e) => self.say(e),
        }
    }

    /// Enter or a click on setting `FIELDS[i]`: flip a switch, open a picker.
    fn settings_activate(&mut self, i: usize) {
        let f = &FIELDS[i];
        match f.kind {
            Kind::Bool(get) => {
                let v = !get(&self.settings);
                self.settings_set(f.key, if v { "true" } else { "false" });
            }
            Kind::Number { .. } => {}
            Kind::Pick(get) => {
                let cur = get(&self.settings).to_string();
                self.open_picker(f.key, &cur);
            }
        }
    }

    /// Change number setting `FIELDS[i]` by `d` steps.
    fn settings_step(&mut self, i: usize, d: f32) {
        let f = &FIELDS[i];
        if let Kind::Number { get, min, max, step } = f.kind {
            let old = get(&self.settings);
            let v = (old + d * step).clamp(min, max);
            if v != old {
                self.settings_set(f.key, &format!("{v}"));
            }
        }
    }

    /// The choices for picker setting `key`, as shown.
    fn choices(&self, key: &str) -> Vec<String> {
        let with_default =
            |v: &[String]| std::iter::once(default_font(key).to_string()).chain(v.iter().cloned()).collect();
        match key {
            "theme" => crate::theme::names(),
            "font_family" => with_default(&self.mono_fonts),
            "ui_font_family" => {
                let mut v: Vec<String> = with_default(&self.all_fonts);
                if let Some(i) = v.iter().position(|f| f == SYSTEM_FONT) {
                    let sys = v.remove(i);
                    v.insert(1, sys);
                }
                v
            }
            "prefix" => super::bindings::PREFIXES.iter().map(|s| (*s).to_string()).collect(),
            _ => vec![],
        }
    }

    /// The popup choosing setting `key`, its current value `cur` selected.
    fn open_picker(&mut self, key: &'static str, cur: &str) {
        let mut choices = self.choices(key);
        let shown = if cur.is_empty() { default_font(key) } else { cur };
        if !choices.iter().any(|c| c == shown) {
            choices.insert(0, shown.to_string());
        }
        self.menu = None;
        self.prompt = None;
        self.finder = Some(crate::finder::Finder::choices(key, choices, shown));
    }

    /// Setting `key` was picked as `label` in its popup.
    pub(super) fn pick_setting(&mut self, key: &str, label: &str) {
        let v = if label == default_font(key) && key.ends_with("font_family") { "" } else { label };
        self.font_preview = None;
        self.settings_set(key, &settings::quote(v));
    }

    /// The picker's selection moved: try it out (themes and fonts) without saving.
    pub(super) fn pick_preview(&mut self) {
        let Some(f) = &self.finder else { return };
        let (Some(key), Some(v)) = (f.pick, f.choice(f.nav.sel)) else { return };
        match key {
            "theme" => {
                if let Ok(t) = crate::theme::load(v, &self.settings.colors) {
                    crate::theme::set(t);
                }
            }
            "font_family" | "ui_font_family" => {
                let v = if v == default_font(key) { String::new() } else { v.to_string() };
                self.font_preview = Some((key, v));
            }
            _ => return,
        }
        self.dirty = true;
    }

    /// The picker closed without a choice: back to the saved theme and fonts.
    pub(super) fn pick_preview_end(&mut self) {
        if let Ok(t) = crate::theme::load(&self.settings.theme, &self.settings.colors) {
            crate::theme::set(t);
        }
        self.font_preview = None;
        self.dirty = true;
    }

    /// The fonts to use: the settings, or what a font picker is trying out, as (terminal family,
    /// UI family, terminal size, UI zoom). While the UI font is "Same as terminal font" it
    /// follows the terminal font's family and size (so both are the system defaults until one
    /// is picked); a UI font of its own is drawn at the default size.
    pub fn font_choice(&self) -> (&str, &str, f32, f32) {
        let s = &self.settings;
        let (mut mono, mut ui) = (s.font_family.as_str(), s.ui_font_family.as_str());
        match &self.font_preview {
            Some(("font_family", v)) => mono = v,
            Some((_, v)) => ui = v,
            None => {}
        }
        let mut zoom = 1.0;
        if ui.is_empty() {
            ui = mono;
            zoom = s.font_size / crate::text::MONO_PT;
        }
        (mono, ui, s.font_size, zoom)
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
        let m = self.mods;
        // A page: about the settings that fit (each row is ROW_H tall).
        let page = self.settings_body(id).map_or(1, |b| (b.h / self.px(ROW_H)) as usize).max(1);
        if input::named(k) == Some(NamedKey::Enter) {
            let i = self.panes.get(&id).and_then(|p| p.settings.as_ref()).and_then(|t| t.shown().get(t.sel).copied());
            if let Some(i) = i {
                self.settings_activate(i);
            }
            return;
        }
        // ←/→ change a number while the search field is empty.
        if let Some(n @ (NamedKey::ArrowLeft | NamedKey::ArrowRight)) = input::named(k) {
            let t = self.panes.get(&id).and_then(|p| p.settings.as_ref());
            let i = t.filter(|t| t.query.is_empty()).and_then(|t| t.shown().get(t.sel).copied());
            if let Some(i) = i.filter(|&i| matches!(FIELDS[i].kind, Kind::Number { .. })) {
                return self.settings_step(i, if n == NamedKey::ArrowRight { 1.0 } else { -1.0 });
            }
        }
        let Some(t) = self.settings_mut(id) else { return };
        let n = t.shown().len();
        if let Some(d) = list::key_step(k, m, page) {
            if n > 0 {
                t.sel = list::step(t.sel, d, n, false);
            }
            return self.settings_reveal(id);
        }
        match input::named(k) {
            Some(NamedKey::Tab) => {
                // The next (previous) section's first setting.
                let shown = t.shown();
                let sec = |k: usize| shown.get(k).map(|&i| FIELDS[i].section);
                let cur = sec(t.sel);
                let mut k = t.sel;
                if m.shift_key() {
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
            Some(NamedKey::Escape) => {
                if t.query.is_empty() {
                    return;
                }
                t.query.clear();
                return self.settings_query_changed(id);
            }
            _ => {
                if field::key(&mut t.query, k, m) == Edit::Changed {
                    self.settings_query_changed(id);
                }
                return;
            }
        }
        self.settings_reveal(id);
    }

    /// ⌘ shortcuts of a focused settings tab. Returns false for the app's own.
    pub(super) fn settings_cmd_key(&mut self, k: &KeyEvent) -> bool {
        let Some(id) = self.focused_settings() else { return false };
        let m = self.mods;
        match self.settings_mut(id).map(|t| field::key(&mut t.query, k, m)) {
            Some(Edit::Changed) => self.settings_query_changed(id),
            Some(Edit::Kept) => {}
            _ => return false,
        }
        true
    }

    pub(super) fn settings_paste(&mut self, id: u32, s: &str) {
        if self.settings_mut(id).is_some_and(|t| field::paste(&mut t.query, s)) {
            self.settings_query_changed(id);
        }
    }

    // ---- mouse ----

    /// What a click at (x, y) in settings tab `id` would hit.
    pub(super) fn settings_hit(&self, id: u32, x: f32, y: f32) -> Option<SettingsHit> {
        let body = self.settings_body(id)?;
        let t = self.panes.get(&id)?.settings.as_ref()?;
        let g = self.settings_geom(body, t);
        if g.search.contains(x, y) {
            return Some(SettingsHit::Search);
        }
        if g.edit.contains(x, y) {
            return Some(SettingsHit::Edit);
        }
        if let Some(&(s, _)) = g.sections.iter().find(|(_, r)| r.contains(x, y)) {
            return Some(SettingsHit::Section(s));
        }
        if !g.content.contains(x, y) {
            return None;
        }
        let (i, row) = g.items.iter().find_map(|&(it, r)| match it {
            Item::Field(i) if r.contains(x, y) => Some((i, r)),
            _ => None,
        })?;
        // A stepper's buttons step; elsewhere on its row only selects.
        if let Kind::Number { .. } = FIELDS[i].kind {
            let (minus, plus) = stepper_buttons(self, g.control(self, row, &FIELDS[i].kind));
            return Some(if minus.contains(x, y) {
                SettingsHit::Step(i, -1.0)
            } else if plus.contains(x, y) {
                SettingsHit::Step(i, 1.0)
            } else {
                SettingsHit::Select(i)
            });
        }
        Some(SettingsHit::Activate(i))
    }

    pub(super) fn settings_press(&mut self, id: u32, x: f32, y: f32) {
        let Some(hit) = self.settings_hit(id, x, y) else { return };
        let Some(t) = self.panes.get(&id).and_then(|p| p.settings.as_ref()) else { return };
        let shown = t.shown();
        let select = |app: &mut App, i: usize| {
            if let Some(t) = app.settings_mut(id) {
                t.sel = shown.iter().position(|&j| j == i).unwrap_or(0);
            }
        };
        match hit {
            SettingsHit::Search => {}
            SettingsHit::Edit => self.open_file(&settings::ensure()),
            SettingsHit::Section(s) => {
                // Jump to the section: select its first setting, its heading at the top.
                let Some(body) = self.settings_body(id) else { return };
                let g = self.settings_geom(body, t);
                let Some(k) = shown.iter().position(|&i| FIELDS[i].section == s) else { return };
                let Some(&(_, hr)) = g.items.iter().find(|(it, _)| *it == Item::Section(s)) else { return };
                let max = (g.total - g.content.h).max(0.0);
                let to = if k == 0 { 0.0 } else { (t.top + hr.y - g.content.y - self.px(8.0)).clamp(0.0, max) };
                if let Some(t) = self.settings_mut(id) {
                    t.sel = k;
                    t.top = to;
                }
            }
            SettingsHit::Select(i) => select(self, i),
            SettingsHit::Step(i, d) => {
                select(self, i);
                self.settings_step(i, d);
            }
            SettingsHit::Activate(i) => {
                select(self, i);
                self.settings_activate(i);
            }
        }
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
