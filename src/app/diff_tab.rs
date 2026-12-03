//! The Uncommitted Changes tab, like Zed's project diff: every changed file's hunks against
//! HEAD, one after the other, added lines green and removed ones red. A file's header has the
//! panel's checkbox to stage it; Enter or a double click opens the file at the line.
use super::{App, Ev, R};
use crate::changes::{self, Entry, FileDiff, LineKind, Staged};
use crate::list::ListNav;
use crate::{input, list};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use winit::event::KeyEvent;
use winit::keyboard::NamedKey;

const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// A row of the tab.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DRow {
    /// Space before a file's header.
    Blank,
    /// File `i`'s header.
    File(usize),
    /// Line `l` of hunk `h` of file `i`.
    Line(usize, usize, usize),
    /// Between two hunks of file `i`.
    Gap(usize),
    /// Why file `i` shows no lines.
    Note(usize),
}

impl DRow {
    pub fn file(self) -> Option<usize> {
        match self {
            DRow::Blank => None,
            DRow::File(i) | DRow::Line(i, ..) | DRow::Gap(i) | DRow::Note(i) => Some(i),
        }
    }
}

pub struct DiffTab {
    pub top: Option<PathBuf>,
    pub files: Vec<FileDiff>,
    pub rows: Vec<DRow>,
    pub nav: ListNav,
    /// Diffs have come in at least once.
    pub loaded: bool,
    /// The load whose result is wanted.
    gen: u64,
    /// File to jump to once loaded.
    want: Option<String>,
    click: Option<(usize, Instant)>,
}

/// Where a diff tab's parts go inside its pane body.
pub struct DiffGeom {
    pub list: R,
    pub row_h: f32,
    /// Width of the line number gutter.
    pub gutter: f32,
}

impl DiffGeom {
    pub fn rows(&self) -> usize {
        ((self.list.h / self.row_h).floor() as usize).max(1)
    }
}

impl DiffTab {
    fn new() -> Self {
        DiffTab {
            top: None,
            files: vec![],
            rows: vec![],
            nav: ListNav::default(),
            loaded: false,
            gen: 0,
            want: None,
            click: None,
        }
    }

    pub fn title(&self) -> String {
        "Uncommitted Changes".into()
    }

    pub fn line(&self, r: DRow) -> Option<&changes::Line> {
        let DRow::Line(i, h, l) = r else { return None };
        self.files.get(i)?.hunks.get(h)?.get(l)
    }

    /// Where row `r` is, to find it again after a reload: (path, new line, old line).
    fn anchor(&self, r: usize) -> Option<(String, Option<u32>, Option<u32>)> {
        let row = *self.rows.get(r)?;
        let path = self.files.get(row.file()?)?.entry.path.clone();
        let l = self.line(row);
        Some((path, l.and_then(|l| l.new), l.and_then(|l| l.old)))
    }

    fn set_files(&mut self, files: Vec<FileDiff>, vis: usize) {
        let at = self.anchor(self.nav.sel);
        let off = self.nav.sel.saturating_sub(self.nav.top);
        self.files = files;
        self.rows.clear();
        for (i, f) in self.files.iter().enumerate() {
            if i > 0 {
                self.rows.push(DRow::Blank);
            }
            self.rows.push(DRow::File(i));
            if f.hunks.is_empty() {
                self.rows.push(DRow::Note(i));
            }
            for (h, hunk) in f.hunks.iter().enumerate() {
                if h > 0 {
                    self.rows.push(DRow::Gap(i));
                }
                self.rows.extend((0..hunk.len()).map(|l| DRow::Line(i, h, l)));
            }
            if !f.hunks.is_empty() && f.note.is_some() {
                self.rows.push(DRow::Note(i));
            }
        }
        self.loaded = true;
        if let Some(p) = self.want.take() {
            return self.jump(&p, vis);
        }
        // Back to the same line of the same file, or that file, keeping it as far down the screen.
        let sel = at.and_then(|(path, new, old)| {
            let fi = self.files.iter().position(|f| f.entry.path == path)?;
            let exact = (new.is_some() || old.is_some())
                .then(|| {
                    self.rows.iter().position(|r| {
                        r.file() == Some(fi) && self.line(*r).is_some_and(|l| l.new == new && l.old == old)
                    })
                })
                .flatten();
            exact.or_else(|| self.rows.iter().position(|r| *r == DRow::File(fi)))
        });
        self.nav.sel = sel.unwrap_or(self.nav.sel).min(self.rows.len().saturating_sub(1));
        self.nav.top = self.nav.sel.saturating_sub(off);
        self.nav.scroll(0, self.rows.len(), vis);
    }

    /// Show file `path` at the top, its first line selected.
    fn jump(&mut self, path: &str, vis: usize) {
        let Some(fi) = self.files.iter().position(|f| f.entry.path == path) else { return };
        let Some(h) = self.rows.iter().position(|r| *r == DRow::File(fi)) else { return };
        self.nav.sel = if matches!(self.rows.get(h + 1), Some(DRow::Line(..))) { h + 1 } else { h };
        self.nav.top = h;
        self.nav.scroll(0, self.rows.len(), vis);
    }

    fn step(&mut self, d: isize, vis: usize) {
        if self.rows.is_empty() {
            return;
        }
        let mut s = list::step(self.nav.sel, d, self.rows.len(), false);
        // Blank rows aren't stops.
        while self.rows[s] == DRow::Blank {
            let n = list::step(s, d.signum(), self.rows.len(), false);
            if n == s {
                break;
            }
            s = n;
        }
        self.nav.sel = s;
        let header = s > 0 && matches!(self.rows[s - 1], DRow::File(_)) && d < 0;
        self.nav.show(if header { s - 1 } else { s }, s, vis);
    }
}

impl App {
    /// The current view's Uncommitted Changes tab, if it has one.
    pub(super) fn current_diff_tab(&self) -> Option<u32> {
        let v = self.current.as_ref()?;
        self.panes_in(v).into_iter().find(|id| self.panes[id].diff.is_some())
    }

    fn diff_mut(&mut self, id: u32) -> Option<&mut DiffTab> {
        self.panes.get_mut(&id)?.diff.as_mut()
    }

    pub fn diff_geom(&self, body: R) -> DiffGeom {
        DiffGeom { list: body, row_h: self.cell_h.round(), gutter: 6.0 * self.cell_w }
    }

    fn diff_rows(&self, id: u32) -> usize {
        self.layout().into_iter().find(|p| p.id == id).map_or(30, |pr| self.diff_geom(pr.body).rows())
    }

    /// Show the current view's Uncommitted Changes tab (opened if there's none), at file `path`;
    /// `focus` gives it the keyboard.
    pub(super) fn open_diff(&mut self, path: Option<String>, focus: bool) {
        let Some(view) = self.current.clone() else { return self.say("open a worktree first") };
        let id = match self.current_diff_tab() {
            Some(id) => id,
            None => {
                let id = self.next_id;
                self.next_id += 1;
                let mut pane = super::Pane::new(id, &view, crate::term::Vt::new(2, 1), None, None, (0, 0));
                pane.diff = Some(DiffTab::new());
                self.insert_pane(pane, &view, true);
                self.apply_layout();
                id
            }
        };
        if let Some(v) = self.views.get_mut(&view) {
            v.reveal(id);
        }
        if focus {
            self.focus_panes();
        }
        let vis = self.diff_rows(id);
        if let Some(d) = self.diff_mut(id) {
            match path {
                Some(p) if d.loaded && d.files.iter().any(|f| f.entry.path == p) => d.jump(&p, vis),
                Some(p) => d.want = Some(p),
                None => {}
            }
        }
        // Fresh diffs come with fresh changes (`git_changes` → `load_diffs`).
        self.refresh_git();
    }

    /// Off the UI thread: diff the changes the panel has against HEAD, for tab `id`.
    pub(super) fn load_diffs(&mut self, id: u32) {
        let Some(ch) = self.git.changes.as_ref() else {
            if let Some(d) = self.diff_mut(id) {
                d.top = None;
                d.set_files(vec![], 1);
            }
            return;
        };
        let (top, entries): (PathBuf, Vec<Entry>) = (ch.top.clone(), ch.entries.clone());
        static GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let gen = GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Some(d) = self.diff_mut(id) else { return };
        d.gen = gen;
        d.top = Some(top.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let files = changes::diffs(&top, &entries);
            let _ = tx.send_event(Ev::GitDiffs(id, gen, files));
        });
    }

    pub(super) fn diffs_done(&mut self, id: u32, gen: u64, files: Vec<FileDiff>) {
        let vis = self.diff_rows(id);
        if let Some(d) = self.diff_mut(id).filter(|d| d.gen == gen) {
            d.set_files(files, vis);
        }
    }

    /// The file of the selected row: its index in the tab.
    fn diff_sel_file(&self, id: u32) -> Option<usize> {
        let d = self.panes.get(&id)?.diff.as_ref()?;
        d.rows.get(d.nav.sel)?.file()
    }

    /// Open the file of row `r` in an editor, at its line (the next line still there for a
    /// removed one).
    fn diff_open(&mut self, id: u32, r: usize) {
        let Some(d) = self.panes.get(&id).and_then(|p| p.diff.as_ref()) else { return };
        let Some(row) = d.rows.get(r).copied() else { return };
        let Some(f) = row.file().and_then(|i| d.files.get(i)) else { return };
        let line = match row {
            DRow::Line(i, h, l) => d.files[i].hunks[h][l..].iter().find_map(|x| x.new),
            _ => f
                .hunks
                .first()
                .and_then(|h| h.iter().find_map(|x| if x.kind == LineKind::Context { None } else { x.new })),
        };
        let path = f.entry.path.clone();
        self.git_open_file(&path, line);
    }

    /// Stage the selected file, or unstage it when it's all staged.
    fn diff_toggle_stage(&mut self, i: usize, id: u32) {
        let Some(e) = self.panes.get(&id).and_then(|p| p.diff.as_ref()?.files.get(i)).map(|f| f.entry.path.clone())
        else {
            return;
        };
        let staged = self.git.changes.as_ref().and_then(|c| c.entry(&e)).map(|e| e.staged);
        self.git_stage(&[e], staged != Some(Staged::Yes));
    }

    /// A key without ⌘ for the focused diff tab.
    pub(super) fn diff_tab_key(&mut self, id: u32, k: &KeyEvent) {
        let vis = self.diff_rows(id);
        let m = self.mods;
        let Some(d) = self.diff_mut(id) else { return };
        if let Some(n) = list::key_step(k, m, vis) {
            return d.step(n, vis);
        }
        match input::named(k) {
            Some(NamedKey::Enter) => {
                let sel = d.nav.sel;
                self.diff_open(id, sel);
            }
            Some(NamedKey::Space) => {
                if let Some(i) = self.diff_sel_file(id) {
                    self.diff_toggle_stage(i, id);
                }
            }
            Some(NamedKey::Home) => {
                d.nav = ListNav::default();
            }
            Some(NamedKey::End) => {
                d.nav.sel = d.rows.len().saturating_sub(1);
                d.nav.show(d.nav.sel, d.nav.sel, vis);
            }
            _ => {}
        }
    }

    /// The checkbox on file header row `r` of a tab whose list is at `g`.
    pub fn diff_check_rect(&self, g: &DiffGeom, y: f32) -> R {
        let d = self.px(14.0);
        R { x: g.list.x + self.px(10.0), w: d, ..R { y, h: g.row_h, ..g.list }.center(d, d) }
    }

    pub(super) fn diff_press(&mut self, id: u32, x: f32, y: f32) {
        let Some(pr) = self.layout().into_iter().find(|p| p.id == id) else { return };
        let g = self.diff_geom(pr.body);
        if !g.list.contains(x, y) {
            return;
        }
        let check = |app: &Self, r: usize, top: usize| {
            let ry = g.list.y + (r - top) as f32 * g.row_h;
            let c = app.diff_check_rect(&g, ry);
            x >= c.x - app.px(3.0) && x <= c.x + c.w + app.px(3.0)
        };
        let Some(d) = self.diff_mut(id) else { return };
        let r = d.nav.top + ((y - g.list.y) / g.row_h).floor() as usize;
        let Some(row) = d.rows.get(r).copied() else { return };
        if row == DRow::Blank {
            return;
        }
        d.nav.sel = r;
        let now = Instant::now();
        let double = d.click.is_some_and(|(j, t)| j == r && now - t < DOUBLE_CLICK);
        d.click = Some((r, now));
        let top = d.nav.top;
        match row {
            DRow::File(i) if check(self, r, top) => self.diff_toggle_stage(i, id),
            DRow::File(_) => self.diff_open(id, r),
            _ if double => self.diff_open(id, r),
            _ => {}
        }
    }

    /// Wheel over a diff tab: `n` lines, positive = up.
    pub(super) fn diff_wheel(&mut self, id: u32, n: i32) {
        let vis = self.diff_rows(id);
        if let Some(d) = self.diff_mut(id) {
            let len = d.rows.len();
            d.nav.scroll(-(n as isize) * 3, len, vis);
        }
    }
}
