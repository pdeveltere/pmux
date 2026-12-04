//! Jobs panel (on the right, below the file explorer): scheduled jobs, one file each in
//! `~/.pmux/jobs/`, by file name. A job whose time has come runs in a new tab of its
//! folder without taking you there; a run missed while pmux was closed happens when it opens.
use super::links::{is_web_page, Link};
use super::{item, sep, Action, App, Ev, Tree, TreeRow, LINK_PT, R};
use crate::api::Reply;
use crate::cron;
use crate::jobs::{self, Job, Output, Past, Run};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Longest sleep between schedule checks while jobs are waiting. The wait is measured on a clock
/// that stops while the Mac sleeps, so a job due during sleep runs at most this long after wake.
const RECHECK: Duration = Duration::from_secs(300);
/// Two clicks on a job this close together open its file.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// A row of the jobs panel.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum JobRow {
    /// Index into `App::jobs`.
    Job(usize),
    /// A past run, listed under its open job: (index into `App::jobs`, into its runs' `past`).
    Run(usize, usize),
    /// Below an open job with more than `jobs::SHOWN` runs: shows its older runs, or hides them again.
    More(usize),
    /// Why a job file can't be used.
    Error(String),
    /// No jobs yet: a click makes one.
    Empty,
}

impl App {
    /// (Re)read the job files. A broken one keeps the jobs from before and says what's wrong.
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
        // The folder sees files come and go (and editors that save by replacing); each file, writes to it.
        let d = jobs::dir();
        let mut watch = vec![d.clone(), d.parent().map(Path::to_path_buf).unwrap_or_else(|| d.clone())];
        watch.extend(self.jobs.iter().map(|j| j.file.clone()));
        self.jobs_watcher.set(watch);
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
        self.job_runs.entry(name).or_default().record(Past { at: cron::now(), pane, error, ..Past::default() });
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

    /// `pmux result` from terminal `me`: add a result to the job run in it.
    pub(super) fn api_result(&mut self, me: Option<u32>, what: &str, text: bool) -> Reply {
        let Some(me) = me else { return Reply::err("not inside a pmux pane") };
        match jobs::add_result(&mut self.job_runs, me, what, text) {
            Ok(_) => {
                jobs::save_runs(&self.job_runs);
                self.dirty = true;
                Reply::ok("")
            }
            Err(e) => Reply::err(e),
        }
    }

    /// Open what job `i`'s run `k` made: pages and links in the browser, other files in an
    /// editor tab.
    pub(super) fn open_results(&mut self, i: usize, k: usize) {
        let Some(p) = self.job_past(i).get(k).cloned() else { return };
        if p.results.is_empty() {
            return self.say(format!("{} at {}: no result", self.jobs[i].name, cron::when(p.at, cron::now())));
        }
        for o in p.results {
            match o {
                Output::Url(u) => self.open_link(Link::Url(u)),
                Output::File(f) if !f.exists() => self.say(format!("{} is gone", crate::config::tilde(&f))),
                Output::File(f) if f.is_dir() || is_web_page(&f) => {
                    self.open_link(Link::File { path: f, line: None, col: None });
                }
                Output::File(f) => {
                    let view = self.job_view(&self.jobs[i].dir);
                    self.open_file_at(&view, &f, None);
                }
            }
        }
    }

    /// The run whose results row `row` shows, if there is one: a run's own; for a job, its
    /// newest run with a result (a job that runs often mostly has nothing new to show).
    pub fn row_results(&self, row: &JobRow) -> Option<(usize, usize)> {
        match *row {
            JobRow::Job(i) => self.job_past(i).iter().rposition(|p| !p.results.is_empty()).map(|k| (i, k)),
            JobRow::Run(i, k) => (!self.job_past(i).get(k)?.results.is_empty()).then_some((i, k)),
            _ => None,
        }
    }

    /// Job `i`'s past runs, oldest first.
    pub fn job_past(&self, i: usize) -> &[Past] {
        self.jobs.get(i).and_then(|j| self.job_runs.get(&j.name)).map_or(&[], |r| &r.past)
    }

    /// Panel rows: an error first, then the jobs, in file order; an open job's runs under it,
    /// newest first: the newest `jobs::SHOWN`, then a row to show the rest.
    pub fn job_rows(&self) -> Vec<JobRow> {
        let mut rows = Vec::new();
        if let Some(e) = &self.jobs_error {
            rows.push(JobRow::Error(e.clone()));
        }
        for (i, j) in self.jobs.iter().enumerate() {
            rows.push(JobRow::Job(i));
            if self.jobs_open.contains(&j.name) {
                let n = self.job_past(i).len();
                let all = self.jobs_all.contains(&j.name);
                let from = if all { 0 } else { n.saturating_sub(jobs::SHOWN) };
                rows.extend((from..n).rev().map(|k| JobRow::Run(i, k)));
                if n > jobs::SHOWN {
                    rows.push(JobRow::More(i));
                }
            }
        }
        if self.jobs.is_empty() && self.jobs_error.is_none() {
            rows.push(JobRow::Empty);
        }
        rows
    }

    // ---- geometry ----

    pub(super) fn jobs_content(&self) -> R {
        self.panel_content(super::Panel::Jobs)
    }

    pub fn jobs_header(&self) -> R {
        self.header_of(self.jobs_content())
    }

    /// The + (new job here) at the right end of the jobs header.
    pub fn jobs_plus(&self) -> R {
        self.header_plus(self.jobs_header())
    }

    /// The panel's rows, scrolled by `jobs_top`.
    pub fn jobs_tree(&self, len: usize) -> Tree {
        let t = self.make_tree(self.below_header(self.jobs_content()), 0, len);
        let top = self.jobs_top.min(len.saturating_sub(t.capacity()));
        Tree { top, ..t }
    }

    /// The result mark of jobs row `t`, at the row's right end.
    pub fn jobs_result_icon(&self, t: &TreeRow) -> R {
        let w = self.px(LINK_PT);
        R { x: t.right - w, w, ..t.bg }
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
            .filter(|&i| matches!(rows[i], JobRow::Job(_) | JobRow::Run(..) | JobRow::More(_) | JobRow::Empty))
    }

    /// Left click: a result mark opens that run's result; a job shows or hides its runs, a
    /// double click opens its file; a run shows its terminal, or what it showed when it closed;
    /// "older runs" shows or hides them; the empty panel makes a job.
    pub(super) fn jobs_click(&mut self, x: f32, y: f32) {
        if self.jobs_plus().contains(x, y) {
            return self.new_job(&self.here());
        }
        let rows = self.job_rows();
        if let Some(row) = self.job_row_at(y) {
            let mark = self.jobs_result_icon(&self.jobs_tree(rows.len()).row(0, row));
            if let Some((i, k)) = self.row_results(&rows[row]).filter(|_| x >= mark.x - self.px(4.0)) {
                return self.open_results(i, k);
            }
        }
        match self.job_row_at(y).map(|i| rows[i].clone()) {
            Some(JobRow::Job(i)) => {
                let now = Instant::now();
                let double = self.job_click.is_some_and(|(j, t)| j == i && now - t < DOUBLE_CLICK);
                self.job_click = Some((i, now));
                if double {
                    self.job_click = None;
                    let f = self.jobs[i].file.clone();
                    return self.open_jobs_file(&f);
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
            Some(JobRow::More(i)) => {
                crate::util::toggle(&mut self.jobs_all, self.jobs[i].name.clone());
                self.jobs_top = self.jobs_tree(self.job_rows().len()).top;
                self.dirty = true;
            }
            Some(JobRow::Empty) => self.new_job(&self.here()),
            _ => {}
        }
    }

    pub(super) fn jobs_menu(&mut self, y: f32, x: f32) {
        let rows = self.job_rows();
        let mut items = Vec::new();
        if let Some(JobRow::Job(i)) = self.job_row_at(y).map(|i| rows[i].clone()) {
            let name = self.jobs[i].name.clone();
            let on = self.jobs[i].enabled;
            if let Some((i, k)) = self.row_results(&JobRow::Job(i)) {
                items.extend([item("Open last result", Action::OpenResults(i, k)), sep()]);
            }
            items.push(item("Run now", Action::RunJob(name.clone())));
            if let Some(id) = self.job_pane(&name) {
                items.push(item("Show last run", Action::ShowPane(id)));
            }
            items.extend([sep(), item(if on { "Disable" } else { "Enable" }, Action::EnableJob(name.clone(), !on))]);
            items.extend([
                sep(),
                item("Edit job", Action::EditJob(self.jobs[i].file.clone())),
                item("Delete job", Action::DeleteJob(name)),
            ]);
        } else if let Some(JobRow::Run(i, k)) = self.job_row_at(y).map(|i| rows[i].clone()) {
            if self.row_results(&JobRow::Run(i, k)).is_some() {
                items.push(item("Open result", Action::OpenResults(i, k)));
            }
            items.push(item("Show", Action::ShowRun(i, k)));
            items.push(item("Run job now", Action::RunJob(self.jobs[i].name.clone())));
            items.extend([sep(), item("Delete run", Action::DeleteRun(i, k))]);
        } else {
            items.push(item("New job…", Action::NewJob(self.here())));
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

    /// Forget job `i`'s run `k`, with its log and results. A terminal it still runs in stays open.
    pub(super) fn delete_run(&mut self, i: usize, k: usize) {
        let Some(name) = self.jobs.get(i).map(|j| j.name.clone()) else { return };
        let Some(r) = self.job_runs.get_mut(&name) else { return };
        let Some(at) = r.past.get(k).map(|p| p.at) else { return };
        r.remove(k);
        if r.past.is_empty() {
            self.jobs_open.remove(&name);
        }
        jobs::save_runs(&self.job_runs);
        let len = self.job_rows().len();
        self.jobs_top = self.jobs_tree(len).top;
        self.dirty = true;
        self.say(format!("deleted {name}'s run of {}", cron::when(at, cron::now())));
    }

    /// Turn job `name` on or off in its file. Turned on, its next run counts from now, so the
    /// times it missed while off don't run it at once.
    pub(super) fn enable_job(&mut self, name: &str, on: bool) {
        let Some(p) = self.jobs.iter().find(|j| j.name == name).map(|j| j.file.clone()) else { return };
        let text = match std::fs::read_to_string(&p) {
            Ok(t) => t,
            Err(e) => return self.say(format!("can't read {}: {e}", crate::config::tilde(&p))),
        };
        let new = match jobs::set_enabled(&text, on) {
            Ok(n) => n,
            Err(e) => return self.say(format!("{}: {e}", crate::config::tilde(&p))),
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

    /// Move job `name`'s file to the Trash and forget its runs, with their logs and results.
    pub(super) fn delete_job(&mut self, name: &str) {
        let Some(p) = self.jobs.iter().find(|j| j.name == name).map(|j| j.file.clone()) else { return };
        if let Err(e) = crate::platform::trash(&p) {
            return self.say(format!("couldn't trash {}: {e}", crate::config::tilde(&p)));
        }
        jobs::forget(&mut self.job_runs, name);
        jobs::save_runs(&self.job_runs);
        self.jobs_open.remove(name);
        self.jobs_all.remove(name);
        self.reload_jobs();
        self.say(format!("job {name} moved to Trash"));
    }

    /// The folder a job made from the panel is for: the one you're looking at.
    fn here(&self) -> PathBuf {
        self.current.clone().or_else(|| self.roots.first().map(|w| w.path.clone())).unwrap_or_else(crate::config::home)
    }

    /// "New job…": a file for a job in `dir` to fill in, named after the folder.
    pub(super) fn new_job(&mut self, dir: &Path) {
        let base = format!("{} job", crate::util::file_name(dir));
        let name = (1..)
            .map(|i| if i == 1 { base.clone() } else { format!("{base} {i}") })
            .find(|n| !jobs::file(n).exists())
            .expect("a free name");
        let p = jobs::file(&name);
        if let Err(e) = std::fs::create_dir_all(jobs::dir())
            .and_then(|()| std::fs::write(&p, jobs::template(&crate::config::tilde(dir))))
        {
            return self.say(format!("can't write {}: {e}", crate::config::tilde(&p)));
        }
        self.open_jobs_file(&p);
        self.say(format!("added {name}: fill in its prompt and schedule, then save (rename the file to rename it)"));
    }

    /// Open a job's file in an editor tab of the current view.
    pub(super) fn open_jobs_file(&mut self, p: &Path) {
        let view = self.current.clone().or_else(|| self.roots.first().map(|w| w.path.clone()));
        if let Some(view) = view {
            self.open_file_at(&view, p, None);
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
