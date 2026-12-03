//! Jobs panel (on the right, below the file explorer): scheduled jobs from
//! `~/.pmux/jobs.toml`, in file order. A job whose time has come runs in a new tab of its
//! folder without taking you there; a run missed while pmux was closed happens when it opens.
use super::{item, sep, Action, App, Ev, Tree, R};
use crate::cron;
use crate::jobs::{self, Job, Past, Run};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Longest sleep between schedule checks while jobs are waiting. The wait is measured on a clock
/// that stops while the Mac sleeps, so a job due during sleep runs at most this long after wake.
const RECHECK: Duration = Duration::from_secs(300);
/// Two clicks on a job this close together open it in `jobs.toml`.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// A row of the jobs panel.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum JobRow {
    /// Index into `App::jobs`.
    Job(usize),
    /// A past run, listed under its open job: (index into `App::jobs`, into its runs' `past`).
    Run(usize, usize),
    /// Why `jobs.toml` can't be used.
    Error(String),
    /// No jobs yet: a click opens `jobs.toml`.
    Empty,
}

impl App {
    /// (Re)read `jobs.toml`. A broken file keeps the jobs from before and says what's wrong.
    pub(super) fn reload_jobs(&mut self) {
        match jobs::load() {
            Ok(j) => {
                self.jobs = j;
                self.jobs_error = None;
            }
            Err(e) => {
                self.say(e.clone());
                self.jobs_error = Some(e);
            }
        }
        // A new job starts counting from now: adding one doesn't run it at once.
        let now = cron::now();
        let mut changed = false;
        for j in &self.jobs {
            if !self.job_runs.contains_key(&j.name) {
                self.job_runs.insert(j.name.clone(), Run { last: now, ..Run::default() });
                changed = true;
            }
        }
        if changed {
            jobs::save_runs(&self.job_runs);
        }
        let p = jobs::path();
        self.jobs_watcher.set(vec![p.clone(), p.parent().map(Path::to_path_buf).unwrap_or(p)]);
        self.jobs_next = self.jobs_due_next();
        self.dirty = true;
    }

    /// When job `j` runs next (unix seconds), if it's on.
    pub fn job_next(&self, j: &Job) -> Option<i64> {
        let last = self.job_runs.get(&j.name).map_or_else(cron::now, |r| r.last);
        j.enabled.then(|| j.schedule.next_after(last)).flatten()
    }

    fn jobs_due_next(&self) -> Option<i64> {
        self.jobs.iter().filter_map(|j| self.job_next(j)).min()
    }

    /// Run every job whose time has come. Cheap when none has: called before each sleep.
    pub fn run_due_jobs(&mut self) {
        let now = cron::now();
        if self.jobs_next.is_none_or(|n| n > now) {
            return;
        }
        let due: Vec<String> =
            self.jobs.iter().filter(|j| self.job_next(j).is_some_and(|t| t <= now)).map(|j| j.name.clone()).collect();
        for name in due {
            self.run_job(&name);
        }
        self.jobs_next = self.jobs_due_next();
    }

    /// When to wake up to run the next job.
    pub(super) fn jobs_deadline(&self) -> Option<Instant> {
        let wait = self.jobs_next? - cron::now();
        Some(Instant::now() + Duration::from_secs(wait.max(0) as u64).min(RECHECK))
    }

    /// The sidebar view a job's folder belongs to (the deepest one holding it), else the folder.
    fn job_view(&self, dir: &Path) -> PathBuf {
        self.roots
            .iter()
            .flat_map(super::Folder::view_paths)
            .filter(|v| dir.starts_with(v))
            .max_by_key(|v| v.components().count())
            .unwrap_or_else(|| dir.to_path_buf())
    }

    /// Run job `name` now: its command in a new tab of its folder, left in the background.
    pub(super) fn run_job(&mut self, name: &str) {
        let Some(j) = self.jobs.iter().find(|j| j.name == name) else { return };
        let (dir, name) = (j.dir.clone(), j.name.clone());
        let started = if dir.is_dir() {
            j.line().and_then(|cmd| self.start_job(&name, &dir, &cmd))
        } else {
            Err(format!("no folder {}", crate::config::tilde(&dir)))
        };
        match &started {
            Ok(_) => self.say(format!("job {name} started")),
            Err(e) => self.say(format!("job {name}: {e}")),
        }
        // It counts as run even when it can't start, so a broken job doesn't retry in a loop.
        let (pane, error) = match started {
            Ok(id) => (Some(id), None),
            Err(e) => (None, Some(e)),
        };
        self.job_runs.entry(name).or_default().record(Past { at: cron::now(), pane, error, log: None });
        jobs::save_runs(&self.job_runs);
        self.jobs_next = self.jobs_due_next();
        self.dirty = true;
    }

    /// `cmd` in a new tab of `dir`, behind the tab you're looking at there. The new terminal.
    fn start_job(&mut self, name: &str, dir: &Path, cmd: &str) -> Result<u32, String> {
        let view = self.job_view(dir);
        let before = self.views.get(&view).map(|v| v.tab);
        let id = self.spawn_pane(&view, dir, true)?;
        if let (Some(t), Some(v)) = (before, self.views.get_mut(&view)) {
            v.tab = t;
        }
        if let Some(p) = self.panes.get_mut(&id) {
            p.title = Some(name.to_string());
            p.unseen = true;
        }
        self.write_pane(id, format!("{cmd}\r").as_bytes());
        Ok(id)
    }

    /// The terminal job `name` last ran in, while it's open.
    pub fn job_pane(&self, name: &str) -> Option<u32> {
        self.job_runs.get(name)?.pane.filter(|id| self.panes.contains_key(id))
    }

    /// A job's terminal closed: keep what it showed with the run.
    pub(super) fn job_pane_closed(&mut self, id: u32, vt: &crate::term::Vt) {
        if !self.job_runs.values().any(|r| r.past.iter().any(|p| p.pane == Some(id))) {
            return;
        }
        if jobs::closed(&mut self.job_runs, id, &vt.transcript()).is_some() {
            jobs::save_runs(&self.job_runs);
            self.dirty = true;
        }
    }

    /// Job `i`'s past runs, oldest first.
    pub fn job_past(&self, i: usize) -> &[Past] {
        self.jobs.get(i).and_then(|j| self.job_runs.get(&j.name)).map_or(&[], |r| &r.past)
    }

    /// Panel rows: an error first, then the jobs, in file order; an open job's runs under it,
    /// newest first.
    pub fn job_rows(&self) -> Vec<JobRow> {
        let mut rows = Vec::new();
        if let Some(e) = &self.jobs_error {
            rows.push(JobRow::Error(e.clone()));
        }
        for (i, j) in self.jobs.iter().enumerate() {
            rows.push(JobRow::Job(i));
            if self.jobs_open.contains(&j.name) {
                rows.extend((0..self.job_past(i).len()).rev().map(|k| JobRow::Run(i, k)));
            }
        }
        if self.jobs.is_empty() && self.jobs_error.is_none() {
            rows.push(JobRow::Empty);
        }
        rows
    }

    // ---- geometry ----

    /// The panel minus its left border.
    pub(super) fn jobs_content(&self) -> R {
        let r = self.jobs_rect();
        let line = if r.w > 0.0 { self.hairline() } else { 0.0 };
        R { x: r.x + line, w: (r.w - line).max(0.0), ..r }
    }

    pub fn jobs_header(&self) -> R {
        self.header_of(self.jobs_content())
    }

    /// The panel's rows, scrolled by `jobs_top`.
    pub fn jobs_tree(&self, len: usize) -> Tree {
        let t = self.make_tree(self.below_header(self.jobs_content()), 0, len);
        let top = self.jobs_top.min(len.saturating_sub(t.capacity()));
        Tree { top, ..t }
    }

    /// Is (x, y) on the line between the explorer and the jobs panel?
    pub(super) fn jobs_edge_at(&self, x: f32, y: f32) -> bool {
        let (a, f) = (self.jobs_rect(), self.top_rect());
        a.h > 0.0 && f.h > 0.0 && x >= a.x && x < a.x + a.w && (y - a.y).abs() <= self.px(3.0)
    }

    /// Drag the panel's top edge to screen y.
    pub(super) fn resize_jobs(&mut self, y: f32) {
        let c = self.right_rect();
        if c.h > 0.0 {
            self.jobs_share = ((c.y + c.h - y) / c.h).clamp(0.0, 1.0);
            self.jobs_top = self.jobs_tree(self.job_rows().len()).top;
        }
    }

    pub(super) fn jobs_scroll(&mut self, n: i32) {
        let len = self.job_rows().len();
        let cap = self.jobs_tree(len).capacity();
        self.jobs_top = (self.jobs_top as i32 - n).clamp(0, len.saturating_sub(cap) as i32) as usize;
    }

    /// The clickable jobs row at screen y.
    pub(super) fn job_row_at(&self, y: f32) -> Option<usize> {
        let rows = self.job_rows();
        self.jobs_tree(rows.len())
            .index_at(y)
            .filter(|&i| matches!(rows[i], JobRow::Job(_) | JobRow::Run(..) | JobRow::Empty))
    }

    /// Left click: a job shows or hides its runs, a double click opens it in `jobs.toml`; a run
    /// shows its terminal, or what it showed when it closed; the empty panel opens `jobs.toml`.
    pub(super) fn jobs_click(&mut self, y: f32) {
        let rows = self.job_rows();
        match self.job_row_at(y).map(|i| rows[i].clone()) {
            Some(JobRow::Job(i)) => {
                let now = Instant::now();
                let double = self.job_click.is_some_and(|(j, t)| j == i && now - t < DOUBLE_CLICK);
                self.job_click = Some((i, now));
                if double {
                    self.job_click = None;
                    return self.edit_jobs(Some(self.jobs[i].line));
                }
                let name = self.jobs[i].name.clone();
                if self.job_past(i).is_empty() && !self.jobs_open.contains(&name) {
                    return self.say(format!("{name} hasn't run yet (right-click: Run now)"));
                }
                crate::util::toggle(&mut self.jobs_open, name);
                self.jobs_top = self.jobs_tree(self.job_rows().len()).top;
                self.dirty = true;
            }
            Some(JobRow::Run(i, k)) => self.show_run(i, k),
            Some(JobRow::Empty) => self.edit_jobs(None),
            _ => {}
        }
    }

    pub(super) fn jobs_menu(&mut self, y: f32, x: f32) {
        let rows = self.job_rows();
        let mut items = Vec::new();
        if let Some(JobRow::Job(i)) = self.job_row_at(y).map(|i| rows[i].clone()) {
            let name = self.jobs[i].name.clone();
            let on = self.jobs[i].enabled;
            items.push(item("Run now", Action::RunJob(name.clone())));
            if let Some(id) = self.job_pane(&name) {
                items.push(item("Show last run", Action::ShowPane(id)));
            }
            items.extend([sep(), item(if on { "Disable" } else { "Enable" }, Action::EnableJob(name, !on))]);
            items.extend([sep(), item("Edit job", Action::EditJobs(Some(self.jobs[i].line)))]);
        } else if let Some(JobRow::Run(i, k)) = self.job_row_at(y).map(|i| rows[i].clone()) {
            items.push(item("Show", Action::ShowRun(i, k)));
            items.push(item("Run job now", Action::RunJob(self.jobs[i].name.clone())));
        } else {
            items.push(item("Edit jobs…", Action::EditJobs(None)));
        }
        self.show_menu(items, x, y);
    }

    /// Job `i`'s run `k`: its terminal while open, else its log, else why it didn't start.
    pub(super) fn show_run(&mut self, i: usize, k: usize) {
        let Some(p) = self.job_past(i).get(k).cloned() else { return };
        let name = self.jobs[i].name.clone();
        let when = cron::when(p.at, cron::now());
        if let Some(id) = p.pane.filter(|id| self.panes.contains_key(id)) {
            return self.show_pane(id);
        }
        match (p.error, p.log) {
            (Some(e), _) => self.say(format!("{name} at {when} didn't start: {e}")),
            (_, Some(log)) if log.exists() => {
                let view = self.job_view(&self.jobs[i].dir);
                self.open_file_at(&view, &log, None);
            }
            _ => self.say(format!("{name} at {when}: no log kept")),
        }
    }

    /// Turn job `name` on or off in `jobs.toml`. Turned on, its next run counts from now, so
    /// the times it missed while off don't run it at once.
    pub(super) fn enable_job(&mut self, name: &str, on: bool) {
        let p = jobs::path();
        let text = match std::fs::read_to_string(&p) {
            Ok(t) => t,
            Err(e) => return self.say(format!("can't read {}: {e}", crate::config::tilde(&p))),
        };
        let new = match jobs::set_enabled(&text, name, on) {
            Ok(n) => n,
            Err(e) => return self.say(e),
        };
        if let Err(e) = std::fs::write(&p, new) {
            return self.say(format!("can't write {}: {e}", crate::config::tilde(&p)));
        }
        if on {
            self.job_runs.entry(name.to_string()).or_default().last = cron::now();
            jobs::save_runs(&self.job_runs);
        }
        self.reload_jobs();
        self.say(format!("job {name} {}", if on { "on" } else { "off" }));
    }

    /// Open `jobs.toml` in an editor tab, at 0-based `line` (made with a short explanation if
    /// there isn't one).
    pub(super) fn edit_jobs(&mut self, line: Option<usize>) {
        let p = jobs::path();
        if !p.exists() {
            if let Some(d) = p.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            if let Err(e) = std::fs::write(&p, jobs::HEADER) {
                return self.say(format!("can't make {}: {e}", crate::config::tilde(&p)));
            }
        }
        self.open_jobs_file(&p, line);
    }

    /// "New job here…": a job for `dir` to fill in, added to `jobs.toml`.
    pub(super) fn new_job(&mut self, dir: &Path) {
        let p = jobs::path();
        let base = format!("{} job", crate::util::file_name(dir));
        let name = (1..)
            .map(|i| if i == 1 { base.clone() } else { format!("{base} {i}") })
            .find(|n| !self.jobs.iter().any(|j| &j.name == n))
            .expect("a free name");
        let mut text = std::fs::read_to_string(&p).unwrap_or_else(|_| jobs::HEADER.to_string());
        text.push_str(&jobs::template(&crate::config::tilde(dir), &name));
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Err(e) = std::fs::write(&p, &text) {
            return self.say(format!("can't write {}: {e}", crate::config::tilde(&p)));
        }
        let line = text.lines().count().saturating_sub(jobs::template("", "").lines().count() - 1);
        self.open_jobs_file(&p, Some(line));
        self.say(format!("added {name}: fill in its prompt and schedule, then save"));
    }

    /// Open `jobs.toml` in an editor tab of the current view, at 0-based `line` (shown at the top).
    fn open_jobs_file(&mut self, p: &Path, line: Option<usize>) {
        let view = self.current.clone().or_else(|| self.roots.first().map(|w| w.path.clone()));
        if let Some(view) = view {
            self.open_file_at(&view, p, line);
        }
    }

    /// Open file `p` in an editor tab of `view` and go there, at 0-based `line` (shown at the top).
    pub(super) fn open_file_at(&mut self, view: &Path, p: &Path, line: Option<usize>) {
        let view = view.to_path_buf();
        match self.open_file_in(&view, p) {
            Ok(id) => {
                if self.current.as_ref() != Some(&view) {
                    self.open_view(view);
                }
                self.focus_panes();
                if let (Some(l), Some(ed)) = (line, self.panes.get_mut(&id).and_then(|p| p.editor.as_mut())) {
                    ed.set_cursor(crate::editor::Pos::new(l, 0), false);
                    ed.top = l;
                    self.reveal_cursor();
                }
            }
            Err(e) => self.say(format!("can't open {}: {e}", crate::util::file_name(p))),
        }
    }
}

/// The event the jobs file watcher sends.
pub(super) fn changed(_: Vec<PathBuf>) -> Ev {
    Ev::Jobs
}
