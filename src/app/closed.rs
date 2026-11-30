//! Recently closed tabs. ⌘⇧T opens the newest again, and the agents panel lists the ones that ran
//! an agent ("Recently closed"), so a tab that vanished with its worktree (pmux deletes merged
//! ones) can be picked back up. Each terminal comes back in the folder it was in, resuming the
//! agent session that ran there. A tab whose worktree is gone gets it back first: same path and
//! branch, the branch made again from the project's HEAD if it was deleted (it was merged, so
//! nothing is lost). Kept on disk, so the list outlives a restart.
use super::{App, Ev};
use crate::git;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Closed tabs kept.
const KEEP: usize = 30;

/// A closed terminal pane, enough to open it again.
#[derive(Clone, Serialize, Deserialize)]
pub struct Closed {
    pub view: PathBuf,
    pub cwd: PathBuf,
    /// Resumes the agent that ran in it.
    pub cmd: Option<String>,
    /// What the agents panel shows: "location · title".
    #[serde(default)]
    pub label: String,
    /// The linked worktree it ran in, to make it again once it's deleted.
    #[serde(default)]
    pub origin: Option<Origin>,
    /// When it closed (seconds since the epoch).
    #[serde(default)]
    pub at: u64,
}

/// A linked worktree: its project's main checkout and its branch.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Debug)]
pub struct Origin {
    pub proj: PathBuf,
    pub branch: String,
}

fn file() -> PathBuf {
    crate::config::state_dir().join("closed.json")
}

/// The saved list (empty in tests: they must not see the user's).
pub fn load() -> Vec<Vec<Closed>> {
    if cfg!(test) {
        return Vec::new();
    }
    std::fs::read(file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl App {
    fn save_closed(&self) {
        if cfg!(test) {
            return;
        }
        let f = file();
        if let (Some(dir), Ok(json)) = (f.parent(), serde_json::to_vec(&self.closed)) {
            let _ = std::fs::create_dir_all(dir);
            let tmp = f.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &f);
            }
        }
    }

    /// The linked worktree at `view`: still listed, or merged and waiting to be deleted.
    fn origin_of(&self, view: &Path) -> Option<Origin> {
        if let Some(m) = self.merged.get(view) {
            return Some(Origin { proj: m.proj.clone(), branch: m.branch.clone() });
        }
        self.projects().find_map(|p| {
            let w = p.worktrees.iter().flatten().find(|w| w.path == view && !w.main)?;
            Some(Origin { proj: p.path.clone(), branch: w.branch.clone() })
        })
    }

    /// Note terminal panes about to close, as one entry.
    pub(super) fn remember_closed(&mut self, ids: &[u32]) {
        let at = now();
        let group: Vec<Closed> = ids
            .iter()
            .filter_map(|id| self.panes.get(id))
            .filter(|p| p.is_term())
            .map(|p| {
                let r = crate::hold::reopen_info(p.id);
                let rest = p.agent_title().unwrap_or_else(|| p.kind().to_string());
                Closed {
                    view: p.view.clone(),
                    cwd: r.as_ref().map_or_else(|| p.view.clone(), |r| r.cwd.clone()),
                    cmd: r.and_then(|r| r.cmd),
                    label: format!("{} · {rest}", self.place(&p.view)),
                    origin: self.origin_of(&p.view),
                    at,
                }
            })
            .collect();
        if !group.is_empty() {
            self.closed.push(group);
            let n = self.closed.len().saturating_sub(KEEP);
            self.closed.drain(..n);
            self.save_closed();
        }
    }

    /// Note every tab of these views, about to close with them.
    pub(super) fn remember_views(&mut self, views: &[PathBuf]) {
        let tabs: Vec<Vec<u32>> = views
            .iter()
            .filter_map(|v| self.views.get(v))
            .flat_map(|v| v.tabs.iter().map(|t| t.panes.clone()))
            .collect();
        for ids in tabs {
            self.remember_closed(&ids);
        }
    }

    /// Closed tabs that ran an agent, newest first: indexes into `closed`.
    pub fn closed_agents(&self) -> Vec<usize> {
        (0..self.closed.len()).rev().filter(|&i| self.closed[i].iter().any(|c| c.cmd.is_some())).collect()
    }

    /// ⌘⇧T: open the most recently closed tab again.
    pub(super) fn reopen_closed(&mut self) {
        match self.closed.len() {
            0 => self.say("no closed tab to reopen"),
            n => self.reopen_at(n - 1),
        }
    }

    /// Open closed tab `i` again: in a new tab of its view, making its worktree again first if
    /// it's gone (off the UI thread; `Ev::ClosedReady` continues).
    pub(super) fn reopen_at(&mut self, i: usize) {
        if i >= self.closed.len() {
            return;
        }
        let group = self.closed.remove(i);
        self.save_closed();
        let view = group[0].view.clone();
        if view.is_dir() {
            return self.open_closed(&group);
        }
        let Some(o) = group[0].origin.clone() else {
            self.say(format!("{} is gone", view.display()));
            self.closed.insert(i, group);
            return self.save_closed();
        };
        self.say(format!("making worktree {} again...", o.branch));
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let r = git::add_at(&o.proj, &view, &o.branch);
            let _ = tx.send_event(Ev::ClosedReady(group, r));
        });
    }

    pub(super) fn closed_ready(&mut self, group: Vec<Closed>, r: Result<(), String>) {
        match r {
            Ok(()) => {
                self.reload_git();
                self.open_closed(&group);
            }
            Err(e) => {
                self.say(format!("couldn't make the worktree again: {e}"));
                self.closed.push(group);
                self.save_closed();
            }
        }
    }

    /// Its terminals in a new tab of their view, each in the folder it was in, resuming the
    /// agent session that ran there.
    fn open_closed(&mut self, group: &[Closed]) {
        let view = group[0].view.clone();
        for (i, c) in group.iter().enumerate() {
            let cwd = if c.cwd.is_dir() { &c.cwd } else { &view };
            match self.spawn_pane(&view, cwd, i == 0) {
                Ok(id) => {
                    if let Some(cmd) = &c.cmd {
                        self.write_pane(id, format!("{cmd}\r").as_bytes());
                    }
                }
                Err(e) => return self.say(format!("spawn failed: {e}")),
            }
        }
        if self.current.as_ref() == Some(&view) {
            self.focus_panes();
        } else {
            self.open_view(view);
        }
    }
}

/// How long ago `at` (a `Closed::at`) was, as `agents::ago` says it.
pub fn closed_ago(at: u64) -> String {
    let age = std::time::Duration::from_secs(now().saturating_sub(at));
    let now = std::time::Instant::now();
    super::ago(now.checked_sub(age).unwrap_or(now))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_entries_without_new_fields_still_load() {
        let json = r#"[[{"view":"/a","cwd":"/a/b","cmd":"claude --resume x"}]]"#;
        let l: Vec<Vec<Closed>> = serde_json::from_str(json).unwrap();
        assert_eq!(l[0][0].cmd.as_deref(), Some("claude --resume x"));
        assert!(l[0][0].origin.is_none());
        let back: Vec<Vec<Closed>> = serde_json::from_slice(&serde_json::to_vec(&l).unwrap()).unwrap();
        assert_eq!(back[0][0].view, PathBuf::from("/a"));
    }
}
