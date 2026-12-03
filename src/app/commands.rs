//! The socket API: `pmux <command>` from inside or outside a pane.
use super::{App, Close, Pane, Removal, State};
use crate::api::{Reply, Request};
use crate::config;
use std::path::PathBuf;
use std::sync::mpsc::Sender;

/// `pmux status` values: the states, plus `clear` to go back to the heuristic.
const STATUS_ARGS: &str = "working|waiting|idle|done|error|clear";

fn here(id: u32, me: Option<u32>) -> &'static str {
    if Some(id) == me {
        "  ◀ here"
    } else {
        ""
    }
}

fn state_str(p: &Pane) -> &'static str {
    p.state().map_or("-", State::as_str)
}

impl App {
    /// A pane by `%N`, `N`, `self` (the caller) or title.
    pub(super) fn resolve(&self, r: &str, caller: Option<&str>) -> Option<u32> {
        let r = if r == "self" { caller? } else { r };
        if let Ok(n) = r.trim_start_matches('%').parse::<u32>() {
            return self.panes.contains_key(&n).then_some(n);
        }
        self.panes.values().find(|p| p.label() == r).map(|p| p.id)
    }

    fn pane_line(&self, p: &Pane, me: Option<u32>) -> String {
        let (ws, proj, wt) = self.names(&p.view);
        format!(
            "%{:<3} {:<8} {:<8} {:<36} {}{}",
            p.id,
            p.kind(),
            state_str(p),
            format!("{ws}/{proj}/{wt}"),
            p.label(),
            here(p.id, me)
        )
    }

    /// Ask-free close for the API: refuses while panes are open unless forced.
    fn api_close(&mut self, c: Close, force: bool) -> Reply {
        let Some((name, _, n)) = self.close_info(&c) else { return Reply::err("no such workspace or project") };
        if n > 0 && !force {
            return Reply::err(format!("{name} has {n} open pane(s); add --force to close them"));
        }
        self.close(c);
        Reply::ok(format!("closed {name}"))
    }

    pub(super) fn on_api(&mut self, req: &Request) -> Reply {
        let caller = req.caller.as_deref();
        let me = caller.and_then(|c| self.resolve(c, None));
        let a: Vec<&str> = req.args.iter().map(String::as_str).collect();
        let force = a.contains(&"--force");
        match a.as_slice() {
            ["ls", ..] => {
                let mut ps: Vec<&Pane> = self.panes.values().collect();
                ps.sort_by_key(|p| p.id);
                Reply::ok(ps.iter().map(|p| self.pane_line(p, me) + "\n").collect::<String>())
            }
            ["whoami", ..] => match me.and_then(|id| self.panes.get(&id)) {
                Some(p) => Reply::ok(self.pane_line(p, None)),
                None => Reply::err("not inside a pmux pane"),
            },
            ["tree", ..] => Reply::ok(self.tree(me)),
            ["read", t, rest @ ..] => {
                let Some(id) = self.resolve(t, caller) else { return Reply::err(format!("no pane {t}")) };
                let n: usize = rest.first().and_then(|n| n.parse().ok()).unwrap_or(usize::MAX);
                let text = self.panes[&id].vt.text();
                let lines: Vec<&str> = text.trim_end().lines().collect();
                Reply::ok(lines[lines.len().saturating_sub(n)..].join("\n"))
            }
            ["send", t, text @ ..] if !text.is_empty() => {
                let Some(id) = self.resolve(t, caller) else { return Reply::err(format!("no pane {t}")) };
                self.write_pane(id, text.join(" ").as_bytes());
                self.panes[&id].enter_later();
                Reply::ok("")
            }
            ["open", path] => self.api_open(me, path),
            ["settings"] => {
                self.open_settings();
                Reply::ok("")
            }
            ["changes"] => {
                self.open_diff(None, true);
                Reply::ok("")
            }
            ["panel", name] => {
                let p = match *name {
                    "sidebar" => super::Panel::Sidebar,
                    "agents" => super::Panel::Agents,
                    "jobs" => super::Panel::Jobs,
                    "git" => super::Panel::Git,
                    "files" => super::Panel::Files,
                    _ => return Reply::err("panel must be one of sidebar, agents, jobs, git, files"),
                };
                self.toggle_panel(p);
                Reply::ok(if self.panel_shown(p) { "shown" } else { "hidden" })
            }
            ["new", rest @ ..] => {
                let (tab, cmd) = match rest {
                    ["--tab", cmd @ ..] => (true, cmd),
                    cmd => (false, cmd),
                };
                self.api_new(me, tab, cmd)
            }
            ["status", st, rest @ ..] => {
                let Some(id) = rest.first().and_then(|t| self.resolve(t, caller)).or(me) else {
                    return Reply::err("no target pane");
                };
                let state = match (*st, State::parse(st)) {
                    ("clear", _) => None,
                    (_, Some(s)) => Some(s),
                    _ => return Reply::err(format!("state must be one of {STATUS_ARGS}")),
                };
                if let Some(p) = self.panes.get_mut(&id) {
                    if p.state != state {
                        p.state_at = std::time::Instant::now();
                    }
                    p.state = state;
                }
                Reply::ok("")
            }
            ["result", "--text", text @ ..] if !text.is_empty() => self.api_result(me, &text.join(" "), true),
            ["result", what] => self.api_result(me, what, false),
            ["title", text @ ..] if !text.is_empty() => match me.and_then(|id| self.panes.get_mut(&id)) {
                Some(p) => {
                    p.title = Some(text.join(" "));
                    Reply::ok("")
                }
                None => Reply::err("not inside a pmux pane"),
            },
            ["ws", "new" | "add", dir, ..] => match self.add_workspace(dir) {
                Ok(name) => Reply::ok(format!("added workspace {name}")),
                Err(e) => Reply::err(e),
            },
            ["ws", "rm", name, ..] => match self.ws_index(name) {
                Some(w) => self.api_close(Close::Folder(self.roots[w].path.clone()), force),
                None => Reply::err(format!("no workspace {name}")),
            },
            ["project", "add", dir, rest @ ..] => {
                // Under: the workspace named with -w; else the deepest folder holding it; else the
                // caller's workspace; else the last one.
                let target = std::fs::canonicalize(config::expand(dir)).ok();
                let parent = match rest {
                    ["-w", ws, ..] => self.ws_index(ws).map(|w| self.roots[w].path.clone()),
                    _ => target
                        .as_ref()
                        .and_then(|t| self.folder_containing(t.parent()?))
                        .map(|f| f.path.clone())
                        .or_else(|| {
                            me.and_then(|id| self.panes.get(&id))
                                .and_then(|p| self.ws_of(&p.view))
                                .map(|w| self.roots[w].path.clone())
                        })
                        .or_else(|| self.roots.last().map(|f| f.path.clone())),
                };
                let Some(parent) = parent else {
                    return Reply::err("no such workspace (create one: pmux ws new <dir>)");
                };
                match self.add_project(Some(&parent), dir) {
                    Ok(name) => Reply::ok(format!("added {name} to {}", config::tilde(&parent))),
                    Err(e) => Reply::err(e),
                }
            }
            ["project", "rm", t, ..] => {
                let path = std::fs::canonicalize(config::expand(t)).ok();
                let hit =
                    self.folders().find(|p| Some(&p.path) == path.as_ref() || p.name == *t).map(|p| p.path.clone());
                match hit {
                    Some(p) => self.api_close(Close::Folder(p), force),
                    None => Reply::err(format!("no folder {t}")),
                }
            }
            _ => Reply::err(format!("unknown command: {} (see pmux --help)", a.join(" "))),
        }
    }

    /// `pmux tree`: the folder tree, worktrees and their panes.
    fn tree(&self, me: Option<u32>) -> String {
        let mut s = String::new();
        for (d, f) in self.flat() {
            let ind = "  ".repeat(d);
            s += &format!("{ind}{}  {}\n", f.name, config::tilde(&f.path));
            let mut views: Vec<(String, PathBuf)> = vec![(String::new(), f.path.clone())];
            views.extend(f.listed().map(|(_, t)| (t.branch.clone(), t.path.clone())));
            for (branch, path) in views {
                let ind = if branch.is_empty() {
                    format!("{ind}  ")
                } else {
                    s += &format!("{ind}  {}  {}\n", branch, config::tilde(&path));
                    format!("{ind}    ")
                };
                for id in self.panes_in(&path) {
                    let pn = &self.panes[&id];
                    s += &format!("{ind}%{} {} [{}] {}{}\n", id, pn.kind(), state_str(pn), pn.label(), here(id, me));
                }
            }
        }
        s
    }

    /// `pmux new [--tab] [cmd…]`: from inside a pane, split that pane's tab without changing which
    /// tab is on screen.
    fn api_new(&mut self, me: Option<u32>, tab: bool, cmd: &[&str]) -> Reply {
        let view = me.and_then(|id| self.panes.get(&id)).map(|p| p.view.clone()).or(self.current.clone());
        let Some(view) = view else { return Reply::err("no current worktree") };
        let shown = self.views.get(&view).map(|v| v.tab);
        if let (Some(id), Some(v), false) = (me, self.views.get_mut(&view), tab) {
            v.reveal(id);
        }
        match self.spawn_pane(&view, &view, tab) {
            Ok(id) => {
                if let (Some(t), Some(v), false) = (shown, self.views.get_mut(&view), tab) {
                    v.tab = t;
                }
                if !cmd.is_empty() {
                    self.write_pane(id, format!("{}\r", cmd.join(" ")).as_bytes());
                }
                Reply::ok(format!("%{id}"))
            }
            Err(e) => Reply::err(e),
        }
    }

    /// `pmux open <file>`: an editor tab in the caller's worktree (or the shown one).
    fn api_open(&mut self, me: Option<u32>, path: &str) -> Reply {
        let p = PathBuf::from(path);
        if !p.is_file() {
            return Reply::err(format!("not a file: {path}"));
        }
        let view = me.and_then(|id| self.panes.get(&id)).map(|p| p.view.clone()).or(self.current.clone());
        let Some(view) = view else { return Reply::err("no current worktree") };
        match self.open_file_in(&view, &p) {
            Ok(id) => Reply::ok(format!("%{id}")),
            Err(e) => Reply::err(e),
        }
    }

    /// `worktree rm <dir> [--force]`: replies on `rtx` once git is done. Without `--force`, git
    /// itself refuses a worktree with uncommitted changes.
    pub(super) fn api_worktree_rm(&mut self, args: &[String], rtx: Sender<Reply>) {
        let t = &args[2];
        let force = args.iter().any(|a| a == "--force");
        let refuse = |m: String| {
            let _ = rtx.send(Reply::err(m));
        };
        let path = std::fs::canonicalize(config::expand(t)).ok();
        let hit = self.folders().find_map(|p| {
            p.worktrees
                .iter()
                .flatten()
                .find(|w| !w.main && Some(&w.path) == path.as_ref())
                .map(|w| (p.path.clone(), w.path.clone()))
        });
        let Some((proj, wt)) = hit else { return refuse(format!("no linked worktree at {t}")) };
        let n = self.panes_in(&wt).len();
        if n > 0 && !force {
            return refuse(format!("worktree has {n} open pane(s); add --force"));
        }
        let name = format!("worktree {}", self.names(&wt).2);
        if self.removing.contains(&wt) {
            return refuse(format!("already deleting {name}"));
        }
        if force {
            self.leave_views(std::slice::from_ref(&wt));
        }
        self.start_removal(Removal { proj, wt, name, force, reply: Some(rtx), auto: None });
    }
}
