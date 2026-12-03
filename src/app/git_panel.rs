//! Git panel, like Zed's: on the right in the file explorer's place, the current checkout's
//! uncommitted changes in Conflicts / Tracked / Untracked sections, each file with a checkbox
//! that stages it, and a commit message box with a Commit button at the bottom. A file's row
//! opens the Uncommitted Changes tab (`diff_tab`) at that file.
use super::{item, sep, Action, App, Ev, Focus, Tree, R};
use crate::changes::{self, Changes, Entry, Section, Staged};
use crate::{input, watch};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use winit::event::{KeyEvent, MouseButton};
use winit::keyboard::{ModifiersState, NamedKey};

const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// Terminal output in the view (an agent at work) refreshes the changes once it has been quiet
/// this long…
const QUIET: Duration = Duration::from_millis(700);
/// …and at least this often while it keeps coming.
const QUIET_MAX: Duration = Duration::from_secs(4);
/// A second Discard within this long of the first goes ahead.
const DISCARD_CONFIRM: Duration = Duration::from_secs(5);
/// Commit message lines shown.
const MSG_LINES: f32 = 4.0;
/// Height of a message line, logical px.
const MSG_LINE_H: f32 = 18.0;
/// The Commit button's height.
const BUTTON_H: f32 = 26.0;

/// What a git panel menu item does, to the file(s) at these paths.
#[derive(Clone, Debug)]
pub enum GitAction {
    Stage(Vec<String>),
    Unstage(Vec<String>),
    Discard(String),
    Open(String),
    Diff(String),
    Commit,
}

/// A row of the panel's list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GitRow {
    Section(Section),
    /// Index into `Changes::entries`.
    File(usize),
}

/// What's under the mouse in the panel.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GitHit {
    Row(usize),
    /// A row's checkbox.
    Check(usize),
    /// The header's Stage All / Unstage All.
    StageAll,
    Msg,
    Commit,
}

/// The panel's state.
pub struct GitPanel {
    /// The view `changes` was read for.
    pub view: Option<PathBuf>,
    /// `None` until read, or when the view isn't in a git checkout (`loaded` tells which).
    pub changes: Option<Changes>,
    pub loaded: bool,
    /// Selected row and first visible row.
    pub sel: usize,
    pub top: usize,
    pub hover: Option<GitHit>,
    /// Commit message being written, per view.
    pub msgs: HashMap<PathBuf, String>,
    /// The message box has the keyboard (else the list does).
    pub typing: bool,
    /// A git command is running (stage, commit, …).
    pub working: bool,
    /// One `git status` at a time; `again` re-runs it when a change came in meanwhile.
    busy: bool,
    again: bool,
    /// A refresh waiting for terminal output to go quiet: (when, first asked).
    due: Option<(Instant, Instant)>,
    watcher: watch::Watcher,
    click: Option<(usize, Instant)>,
    /// Discard asked once for this path: the next one goes ahead.
    discard: Option<(String, Instant)>,
    /// Sections folded away (their header stays).
    pub folded: HashSet<Section>,
}

impl GitPanel {
    pub fn new(tx: super::Tx) -> Self {
        GitPanel {
            view: None,
            changes: None,
            loaded: false,
            sel: 0,
            top: 0,
            hover: None,
            msgs: HashMap::new(),
            typing: false,
            working: false,
            busy: false,
            again: false,
            due: None,
            watcher: watch::Watcher::new(tx, |_| Ev::GitFs),
            click: None,
            discard: None,
            folded: HashSet::new(),
        }
    }

    /// The list's rows: each non-empty section's header, then its files unless it's folded.
    pub fn rows(&self) -> Vec<GitRow> {
        let Some(ch) = &self.changes else { return vec![] };
        let mut rows = Vec::new();
        let mut last = None;
        for (i, e) in ch.entries.iter().enumerate() {
            let s = e.kind.section();
            if last != Some(s) {
                rows.push(GitRow::Section(s));
                last = Some(s);
            }
            if !self.folded.contains(&s) {
                rows.push(GitRow::File(i));
            }
        }
        rows
    }

    /// The files row `r` stands for: one, or a whole section.
    pub fn entries_of(&self, r: GitRow) -> Vec<&Entry> {
        let Some(ch) = &self.changes else { return vec![] };
        match r {
            GitRow::File(i) => ch.entries.get(i).into_iter().collect(),
            GitRow::Section(s) => ch.entries.iter().filter(|e| e.kind.section() == s).collect(),
        }
    }

    /// The checkbox state of row `r`: all staged, some, or none.
    pub fn staged_of(&self, r: GitRow) -> Staged {
        let es = self.entries_of(r);
        if es.is_empty() {
            return Staged::No;
        }
        if es.iter().all(|e| e.staged == Staged::Yes) {
            Staged::Yes
        } else if es.iter().all(|e| e.staged == Staged::No) {
            Staged::No
        } else {
            Staged::Partly
        }
    }

    pub fn msg(&self) -> &str {
        self.view.as_ref().and_then(|v| self.msgs.get(v)).map_or("", String::as_str)
    }

    fn msg_mut(&mut self) -> Option<&mut String> {
        Some(self.msgs.entry(self.view.clone()?).or_default())
    }
}

impl App {
    // ---- showing ----

    pub fn git_shown(&self) -> bool {
        self.show_git && self.current.is_some()
    }

    /// ⌘⇧G: show and focus the git panel; when it already has focus, hide it.
    pub(super) fn toggle_git(&mut self) {
        if self.current.is_none() {
            return self.say("open a worktree to see its changes");
        }
        if self.show_git && self.focus == Focus::Git {
            return self.hide_git();
        }
        self.show_git_panel();
        self.focus = Focus::Git;
    }

    /// Show the panel in the explorer's place, leaving the focus where it is.
    pub(super) fn show_git_panel(&mut self) {
        if self.current.is_none() {
            return self.say("open a worktree to see its changes");
        }
        if self.show_git {
            return;
        }
        if self.show_files {
            self.hide_files();
        }
        self.show_git = true;
        self.refresh_git();
    }

    pub(super) fn hide_git(&mut self) {
        self.show_git = false;
        self.git.hover = None;
        self.git.typing = false;
        if self.focus == Focus::Git {
            self.focus_default();
        }
        if !self.git_wanted() {
            self.git.watcher.set(vec![]);
        }
    }

    /// Something shows the current view's changes: the panel, or an Uncommitted Changes tab.
    fn git_wanted(&self) -> bool {
        self.git_shown() || self.current_diff_tab().is_some()
    }

    // ---- reading ----

    /// Off the UI thread: re-read the current view's changes. At most one runs at a time.
    pub fn refresh_git(&mut self) {
        self.git.due = None;
        if !self.git_wanted() {
            return;
        }
        let Some(view) = self.current.clone() else { return };
        if self.git.view.as_ref() != Some(&view) {
            self.git.view = Some(view.clone());
            self.git.changes = None;
            self.git.loaded = false;
            self.git.sel = 0;
            self.git.top = 0;
            self.git.discard = None;
        }
        if self.git.busy {
            self.git.again = true;
            return;
        }
        self.git.busy = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let ch = changes::changes(&view);
            let _ = tx.send_event(Ev::GitChanges(view, ch));
        });
    }

    /// Changes for `view` were read.
    pub(super) fn git_changes(&mut self, view: &Path, ch: Option<Changes>) {
        self.git.busy = false;
        if self.git.view.as_deref() == Some(view) {
            let mut watch = ch.as_ref().map(|c| c.dirs.clone()).unwrap_or_default();
            watch.extend(ch.as_ref().map(|c| c.files.clone()).unwrap_or_default());
            if self.git_wanted() {
                self.git.watcher.set(watch);
            }
            // Keep the selection on the same file when the list changes around it.
            let rows = self.git.rows();
            let picked = rows.get(self.git.sel).and_then(|r| match r {
                GitRow::File(i) => self.git.changes.as_ref().map(|c| c.entries[*i].path.clone()),
                GitRow::Section(_) => None,
            });
            self.git.changes = ch;
            self.git.loaded = true;
            let rows = self.git.rows();
            if let Some(p) = picked {
                let ch = self.git.changes.as_ref();
                if let Some(k) = rows
                    .iter()
                    .position(|r| matches!(r, GitRow::File(i) if ch.is_some_and(|c| c.entries[*i].path == p)))
                {
                    self.git.sel = k;
                }
            }
            self.git.sel = self.git.sel.min(rows.len().saturating_sub(1));
            self.git_clamp_top();
            if let Some(id) = self.current_diff_tab() {
                self.load_diffs(id);
            }
        }
        if std::mem::take(&mut self.git.again) {
            self.refresh_git();
        }
    }

    /// Terminal output in pane `id`'s view: refresh once it goes quiet (an agent edited files).
    pub(super) fn git_output(&mut self, view: &Path) {
        if self.current.as_deref() != Some(view) || !self.git_wanted() {
            return;
        }
        let now = Instant::now();
        let first = self.git.due.map_or(now, |(_, f)| f);
        self.git.due = Some(((now + QUIET).min(first + QUIET_MAX), first));
    }

    pub(super) fn git_deadline(&self) -> Option<Instant> {
        self.git.due.map(|(t, _)| t)
    }

    /// Run a refresh whose time has come. Cheap when none has: called before each sleep.
    pub fn run_due_git(&mut self) {
        if self.git.due.is_some_and(|(t, _)| t <= Instant::now()) {
            self.refresh_git();
        }
    }

    // ---- changing ----

    /// Run `f` on the current checkout off the UI thread; then say what happened and re-read.
    fn git_run(&mut self, f: impl FnOnce(&Path) -> Result<String, String> + Send + 'static) {
        let Some(top) = self.git.changes.as_ref().map(|c| c.top.clone()) else { return };
        let Some(view) = self.git.view.clone() else { return };
        self.git.working = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let r = f(&top);
            let _ = tx.send_event(Ev::GitDone(view, r));
        });
    }

    pub(super) fn git_done(&mut self, view: &Path, r: Result<String, String>) {
        self.git.working = false;
        match r {
            Ok(m) if m.is_empty() => {}
            Ok(m) => {
                if let Some(c) = m.strip_prefix("committed ") {
                    self.git.msgs.remove(view);
                    self.say(format!("committed {c}"));
                } else {
                    self.say(m);
                }
            }
            Err(e) => self.say(e),
        }
        self.refresh_git();
    }

    fn git_entries(&self, paths: &[String]) -> Vec<Entry> {
        let Some(ch) = &self.git.changes else { return vec![] };
        paths.iter().filter_map(|p| ch.entry(p).cloned()).collect()
    }

    /// Stage these files, or unstage them; the checkboxes flip at once.
    pub(super) fn git_stage(&mut self, paths: &[String], on: bool) {
        let es = self.git_entries(paths);
        if es.is_empty() {
            return;
        }
        if let Some(ch) = &mut self.git.changes {
            for e in ch.entries.iter_mut().filter(|e| paths.contains(&e.path)) {
                e.staged = if on { Staged::Yes } else { Staged::No };
            }
        }
        self.git_run(move |top| {
            if on { changes::stage(top, &es) } else { changes::unstage(top, &es) }.map(|()| String::new())
        });
    }

    /// The checkbox of row `r`: stage what it stands for, or unstage it when all of it is staged.
    fn git_toggle_row(&mut self, r: GitRow) {
        let on = self.git.staged_of(r) != Staged::Yes;
        let paths: Vec<String> = self.git.entries_of(r).iter().map(|e| e.path.clone()).collect();
        self.git_stage(&paths, on);
    }

    /// Stage All, or Unstage All when everything is staged.
    fn git_stage_all(&mut self) {
        let Some(ch) = &self.git.changes else { return };
        let all = !ch.entries.is_empty() && ch.entries.iter().all(|e| e.staged == Staged::Yes);
        let paths: Vec<String> = ch.entries.iter().map(|e| e.path.clone()).collect();
        self.git_stage(&paths, !all);
    }

    /// Commit with the message box's text: what's staged, else every tracked change.
    pub(super) fn git_commit(&mut self) {
        let Some(ch) = &self.git.changes else { return self.say("not a git checkout") };
        if self.git.working {
            return self.say("git is busy, try again");
        }
        let msg = self.git.msg().trim().to_string();
        let staged = ch.staged_count() > 0;
        let tracked = ch.entries.iter().any(|e| e.kind != changes::Kind::Untracked);
        if !staged && !tracked {
            return self.say(if ch.entries.is_empty() { "nothing to commit" } else { "stage a file to commit it" });
        }
        if msg.is_empty() {
            self.show_git_panel();
            self.focus = Focus::Git;
            self.git.typing = true;
            return self.say("write a commit message first");
        }
        self.git_run(move |top| changes::commit(top, &msg, !staged).map(|sha| format!("committed {sha}")));
    }

    /// Discard the changes to `path`; asks first (a second Discard goes ahead).
    fn git_discard(&mut self, path: String) {
        let armed = self.git.discard.as_ref().is_some_and(|(p, t)| *p == path && t.elapsed() < DISCARD_CONFIRM);
        if !armed {
            let name = path.rsplit('/').next().unwrap_or(&path).to_string();
            self.git.discard = Some((path, Instant::now()));
            return self.say(format!("discard the changes to {name}? Discard again to confirm"));
        }
        self.git.discard = None;
        let Some(e) = self.git_entries(std::slice::from_ref(&path)).pop() else { return };
        self.git_run(move |top| changes::discard(top, &e).map(|()| format!("discarded {}", e.path)));
    }

    pub(super) fn git_action(&mut self, a: GitAction) {
        match a {
            GitAction::Stage(p) => self.git_stage(&p, true),
            GitAction::Unstage(p) => self.git_stage(&p, false),
            GitAction::Discard(p) => self.git_discard(p),
            GitAction::Open(p) => self.git_open_file(&p, None),
            GitAction::Diff(p) => self.open_diff(Some(p), true),
            GitAction::Commit => self.git_commit(),
        }
    }

    /// Open changed file `path` (relative to the checkout) in an editor, at 1-based `line`.
    pub(super) fn git_open_file(&mut self, path: &str, line: Option<u32>) {
        let Some(top) = self.git.changes.as_ref().map(|c| c.top.clone()) else { return };
        let p = top.join(path);
        if !p.is_file() {
            return self.say(format!("{path} is gone"));
        }
        let Some(view) = self.current.clone() else { return };
        self.open_file_at(&view, &p, line.map(|l| (l as usize).saturating_sub(1)));
    }

    // ---- geometry ----

    /// The panel minus its left border.
    fn git_content(&self) -> R {
        let r = self.git_rect();
        let line = if r.w > 0.0 { self.hairline() } else { 0.0 };
        R { x: r.x + line, w: (r.w - line).max(0.0), ..r }
    }

    pub fn git_header(&self) -> R {
        self.header_of(self.git_content())
    }

    /// Stage All / Unstage All, at the header's right end.
    pub fn git_stage_all_rect(&self) -> R {
        let h = self.git_header();
        if h.h <= 0.0 || self.git.changes.as_ref().is_none_or(|c| c.entries.is_empty()) {
            return R::default();
        }
        let w = self.px(84.0).min(h.w / 2.0);
        R { x: h.x + h.w - w - self.px(6.0), w, ..h.center(w, self.px(22.0)) }
    }

    /// The bottom part: message box and Commit button.
    pub fn git_commit_area(&self) -> R {
        let c = self.below_header(self.git_content());
        let want = self.px(MSG_LINES * MSG_LINE_H + 8.0 + BUTTON_H + 24.0);
        let h = want.min((c.h - self.px(super::ROW_H * 2.0)).max(0.0));
        R { y: c.y + c.h - h, h, ..c }
    }

    pub fn git_msg_rect(&self) -> R {
        let a = self.git_commit_area();
        let pad = self.px(8.0);
        let h = (a.h - BUTTON_H * self.ui_scale() - 3.0 * pad).max(0.0);
        R { x: a.x + pad, y: a.y + pad, w: (a.w - 2.0 * pad).max(0.0), h }
    }

    pub fn git_commit_rect(&self) -> R {
        let a = self.git_commit_area();
        let m = self.git_msg_rect();
        let w = self.px(110.0).min(m.w);
        let h = self.px(BUTTON_H);
        R { x: m.x + m.w - w, y: m.y + m.h + self.px(8.0), w, h: h.min((a.y + a.h - m.y - m.h).max(0.0)) }
    }

    /// Height of a message line, physical px.
    pub fn git_msg_line_h(&self) -> f32 {
        self.px(MSG_LINE_H)
    }

    pub fn git_tree(&self, len: usize) -> Tree {
        let c = self.below_header(self.git_content());
        let area = R { h: (self.git_commit_area().y - c.y).max(0.0), ..c };
        let t = self.make_tree(area, 0, len);
        Tree { top: self.git.top.min(len.saturating_sub(t.capacity())), ..t }
    }

    fn git_clamp_top(&mut self) {
        let len = self.git.rows().len();
        let t = self.git_tree(len);
        let (cap, sel) = (t.capacity(), self.git.sel);
        let mut top = self.git.top.min(sel).max((sel + 1).saturating_sub(cap));
        top = top.min(len.saturating_sub(cap));
        self.git.top = top;
    }

    /// A row's checkbox, at its right end.
    pub fn git_check_rect(&self, t: &super::TreeRow) -> R {
        let d = self.px(14.0);
        R { x: t.right - d, w: d, ..t.bg.center(d, d) }
    }

    /// Fold section `s` away, or show its files again.
    fn git_fold(&mut self, s: Section, fold: Option<bool>) {
        let on = fold.unwrap_or(!self.git.folded.contains(&s));
        if on {
            self.git.folded.insert(s);
        } else {
            self.git.folded.remove(&s);
        }
        if let Some(k) = self.git.rows().iter().position(|r| *r == GitRow::Section(s)) {
            self.git.sel = k;
        }
        self.git_clamp_top();
    }

    pub(super) fn git_hit(&self, x: f32, y: f32) -> Option<GitHit> {
        if self.git_stage_all_rect().contains(x, y) {
            return Some(GitHit::StageAll);
        }
        if self.git_commit_rect().contains(x, y) {
            return Some(GitHit::Commit);
        }
        if self.git_msg_rect().contains(x, y) {
            return Some(GitHit::Msg);
        }
        let rows = self.git.rows();
        let t = self.git_tree(rows.len());
        let i = t.index_at(y)?;
        let pad = self.px(3.0);
        let c = self.git_check_rect(&t.row(0, i));
        Some(if x >= c.x - pad && x <= c.x + c.w + pad { GitHit::Check(i) } else { GitHit::Row(i) })
    }

    // ---- mouse and keys ----

    pub(super) fn git_click(&mut self, b: MouseButton, x: f32, y: f32) {
        let hit = self.git_hit(x, y);
        self.focus = Focus::Git;
        if b == MouseButton::Right {
            let row = match hit {
                Some(GitHit::Row(i) | GitHit::Check(i)) => Some(i),
                _ => None,
            };
            return self.git_menu(row, x, y);
        }
        if b != MouseButton::Left {
            return;
        }
        self.git.typing = hit == Some(GitHit::Msg);
        let rows = self.git.rows();
        match hit {
            Some(GitHit::StageAll) => self.git_stage_all(),
            Some(GitHit::Commit) => self.git_commit(),
            Some(GitHit::Check(i)) => {
                self.git.sel = i;
                self.git_toggle_row(rows[i]);
            }
            Some(GitHit::Row(i)) => {
                self.git.sel = i;
                let now = Instant::now();
                let double = self.git.click.is_some_and(|(j, t)| j == i && now - t < DOUBLE_CLICK);
                self.git.click = Some((i, now));
                match rows[i] {
                    GitRow::Section(s) => self.git_fold(s, None),
                    GitRow::File(k) => {
                        let Some(path) = self.git.changes.as_ref().map(|c| c.entries[k].path.clone()) else { return };
                        if double {
                            self.git_open_file(&path, None);
                        } else {
                            self.open_diff(Some(path), false);
                        }
                    }
                }
            }
            Some(GitHit::Msg) | None => {}
        }
    }

    fn git_menu(&mut self, row: Option<usize>, x: f32, y: f32) {
        let rows = self.git.rows();
        let mut items = Vec::new();
        if let Some(i) = row {
            self.git.sel = i;
            let paths: Vec<String> = self.git.entries_of(rows[i]).iter().map(|e| e.path.clone()).collect();
            let staged = self.git.staged_of(rows[i]);
            if staged != Staged::Yes {
                items.push(item("Stage", Action::Git(GitAction::Stage(paths.clone()))));
            }
            if staged != Staged::No {
                items.push(item("Unstage", Action::Git(GitAction::Unstage(paths.clone()))));
            }
            if let (GitRow::File(_), [p]) = (rows[i], paths.as_slice()) {
                items.extend([
                    sep(),
                    item("Open Diff", Action::Git(GitAction::Diff(p.clone()))),
                    item("Open File", Action::Git(GitAction::Open(p.clone()))),
                    item("Copy Path", Action::Copy(p.clone())),
                    sep(),
                    item("Discard Changes…", Action::Git(GitAction::Discard(p.clone()))),
                ]);
            }
        }
        if self.git.changes.as_ref().is_some_and(|c| !c.entries.is_empty()) {
            if !items.is_empty() {
                items.push(sep());
            }
            items.push(item("Commit", Action::Git(GitAction::Commit)));
        }
        if !items.is_empty() {
            self.show_menu(items, x, y);
        }
    }

    pub(super) fn git_scroll(&mut self, n: i32) {
        let len = self.git.rows().len();
        let cap = self.git_tree(len).capacity();
        self.git.top = (self.git.top as i32 - n).clamp(0, len.saturating_sub(cap) as i32) as usize;
    }

    /// A key without ⌘ while the panel has the keyboard.
    pub(super) fn git_key(&mut self, k: &KeyEvent) {
        let m = self.mods;
        if self.git.typing {
            return self.git_msg_key(k, m);
        }
        let rows = self.git.rows();
        let vis = self.git_tree(rows.len()).capacity();
        if let Some(d) = crate::list::key_step(k, m, vis) {
            if !rows.is_empty() {
                self.git.sel = crate::list::step(self.git.sel, d, rows.len(), false);
                self.git_clamp_top();
            }
            return;
        }
        let sel = rows.get(self.git.sel).copied();
        match input::named(k) {
            Some(NamedKey::Escape) => self.focus_default(),
            Some(NamedKey::Tab) => self.git.typing = true,
            Some(NamedKey::Space) => {
                if let Some(r) = sel {
                    self.git_toggle_row(r);
                }
            }
            Some(NamedKey::Enter) => match sel {
                Some(GitRow::File(i)) => {
                    let p = self.git.changes.as_ref().map(|c| c.entries[i].path.clone());
                    self.open_diff(p, true);
                }
                Some(GitRow::Section(s)) => self.git_fold(s, None),
                None => {}
            },
            Some(n @ (NamedKey::ArrowLeft | NamedKey::ArrowRight)) => {
                let fold = n == NamedKey::ArrowLeft;
                match sel {
                    Some(GitRow::Section(s)) => self.git_fold(s, Some(fold)),
                    Some(GitRow::File(i)) if fold => {
                        let s = self.git.changes.as_ref().map(|c| c.entries[i].kind.section());
                        if let Some(s) = s {
                            self.git_fold(s, Some(true));
                        }
                    }
                    _ => {}
                }
            }
            Some(NamedKey::Home) => {
                self.git.sel = 0;
                self.git_clamp_top();
            }
            Some(NamedKey::End) => {
                self.git.sel = rows.len().saturating_sub(1);
                self.git_clamp_top();
            }
            _ => {}
        }
    }

    /// A key for the commit message: typing, Enter for a new line, Esc / Tab back to the list.
    fn git_msg_key(&mut self, k: &KeyEvent, m: ModifiersState) {
        match input::named(k) {
            Some(NamedKey::Escape | NamedKey::Tab) => self.git.typing = false,
            Some(NamedKey::Enter) => {
                if let Some(s) = self.git.msg_mut() {
                    s.push('\n');
                }
            }
            _ => {
                if let Some(s) = self.git.msg_mut() {
                    crate::field::key(s, k, m);
                }
            }
        }
    }

    /// ⌘ shortcuts while the panel has the keyboard. Returns false for the app's own.
    pub(super) fn git_cmd_key(&mut self, k: &KeyEvent) -> bool {
        if self.focus != Focus::Git || !self.git_shown() {
            return false;
        }
        let m = self.mods;
        if input::named(k) == Some(NamedKey::Enter) {
            self.git_commit();
            return true;
        }
        if !self.git.typing {
            return false;
        }
        if input::base_char(k, ModifiersState::empty()) == Some('v') {
            if let Some(t) = crate::platform::clipboard_get() {
                self.git_paste(&t);
            }
            return true;
        }
        self.git.msg_mut().is_some_and(|s| crate::field::key(s, k, m) != crate::field::Edit::Unhandled)
    }

    /// Paste into the message box (when it has the keyboard). True if it took the text.
    pub(super) fn git_paste(&mut self, t: &str) -> bool {
        if self.focus != Focus::Git || !self.git.typing {
            return false;
        }
        if let Some(s) = self.git.msg_mut() {
            s.extend(t.replace("\r\n", "\n").chars().filter(|c| *c == '\n' || !c.is_control()));
        }
        true
    }
}
