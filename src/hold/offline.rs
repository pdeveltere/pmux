//! `pmux` commands answered by the holder while no window is open.
use super::*;

const STATUS_ARGS: &str = "working|waiting|idle|done|error|clear";

impl Term {
    fn kind(&self) -> &str {
        self.info.agent.as_deref().unwrap_or("shell")
    }
    /// Same rules as the window: explicit state, else the screen; output only counts until the
    /// screen has given a verdict.
    fn state(&self) -> &str {
        use crate::detect::Screen;
        if let Some(s) = &self.info.meta.state {
            return s;
        }
        match self.screen {
            Some(Screen::Blocked) => return "waiting",
            Some(Screen::Working) => return "working",
            _ => {}
        }
        if self.info.agent.is_none() {
            "-"
        } else if self.screen.is_none() && self.last_output.elapsed() < WORKING_QUIET {
            "working"
        } else if self.info.worked {
            "done"
        } else {
            "idle"
        }
    }
    fn label(&self) -> String {
        self.info.meta.title.clone().or_else(|| self.title.clone()).unwrap_or_else(|| self.kind().to_string())
    }
    fn place(&self) -> String {
        let env = |k: &str| self.spawn.env.iter().find(|(n, _)| n == k).map_or("", |(_, v)| v.as_str()).to_string();
        format!("{}/{}/{}", env("PMUX_WORKSPACE"), env("PMUX_PROJECT"), env("PMUX_WORKTREE"))
    }
    fn line(&self, me: Option<u32>) -> String {
        let here = if Some(self.info.id) == me { "  ◀ here" } else { "" };
        format!(
            "%{:<3} {:<8} {:<8} {:<36} {}{}",
            self.info.id,
            self.kind(),
            self.state(),
            self.place(),
            self.label(),
            here
        )
    }
}

impl Holder {
    /// A terminal by `%N`, `N`, `self` (the caller) or title.
    fn resolve(&self, r: &str, caller: Option<&str>) -> Option<u32> {
        let r = if r == "self" { caller? } else { r };
        if let Ok(n) = r.trim_start_matches('%').parse::<u32>() {
            return self.terms.contains_key(&n).then_some(n);
        }
        self.terms.values().find(|t| t.label() == r).map(|t| t.info.id)
    }

    /// `pmux <command>` while no window is open: everything about terminals; nothing about the
    /// sidebar, editors or the screen.
    pub(super) fn api(&mut self, req: &crate::api::Request) -> crate::api::Reply {
        use crate::api::Reply;
        let caller = req.caller.as_deref();
        let me = caller.and_then(|c| self.resolve(c, None));
        let a: Vec<&str> = req.args.iter().map(String::as_str).collect();
        match a.as_slice() {
            ["ls" | "tree", ..] => Reply::ok(self.terms.values().map(|t| t.line(me) + "\n").collect::<String>()),
            ["whoami", ..] => match me.and_then(|id| self.terms.get(&id)) {
                Some(t) => Reply::ok(t.line(None)),
                None => Reply::err("not inside a pmux pane"),
            },
            ["read", r, rest @ ..] => {
                let Some(id) = self.resolve(r, caller) else { return Reply::err(format!("no pane {r}")) };
                let n: usize = rest.first().and_then(|n| n.parse().ok()).unwrap_or(usize::MAX);
                let text = self.terms[&id].vt.text();
                let lines: Vec<&str> = text.trim_end().lines().collect();
                Reply::ok(lines[lines.len().saturating_sub(n)..].join("\n"))
            }
            ["send", r, text @ ..] if !text.is_empty() => {
                let Some(id) = self.resolve(r, caller) else { return Reply::err(format!("no pane {r}")) };
                self.send_text(id, &text.join(" "));
                Reply::ok("")
            }
            ["status", st, rest @ ..] => {
                let Some(id) = rest.first().and_then(|r| self.resolve(r, caller)).or(me) else {
                    return Reply::err("no target pane");
                };
                let state = match *st {
                    "clear" => None,
                    "working" | "waiting" | "idle" | "done" | "error" => Some(st.to_string()),
                    _ => return Reply::err(format!("state must be one of {STATUS_ARGS}")),
                };
                if let Some(t) = self.terms.get_mut(&id) {
                    t.info.meta.state = state;
                }
                self.save();
                Reply::ok("")
            }
            ["title", text @ ..] if !text.is_empty() => match me.and_then(|id| self.terms.get_mut(&id)) {
                Some(t) => {
                    t.info.meta.title = Some(text.join(" "));
                    self.save();
                    Reply::ok("")
                }
                None => Reply::err("not inside a pmux pane"),
            },
            // From the agent's own hook: which session runs in this terminal (for resuming it).
            ["agent-session", _agent, sid] => match me.and_then(|id| self.terms.get_mut(&id)) {
                Some(t) => {
                    t.session = Some(sid.to_string());
                    self.save();
                    Reply::ok("")
                }
                None => Reply::err("not inside a pmux pane"),
            },
            // From the agent's hook: it works in another folder now (`cd`, `EnterWorktree`).
            ["agent-cwd", _agent, dir] => match me {
                Some(id) => {
                    let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| PathBuf::from(dir));
                    // Its hook knows better than its process: don't also follow that.
                    if let Some(t) = self.terms.get_mut(&id) {
                        t.hooked_cwd = true;
                    }
                    self.set_cwd(id, &dir);
                    Reply::ok("")
                }
                None => Reply::err("not inside a pmux pane"),
            },
            ["new", rest @ ..] => {
                let cmd = match rest {
                    ["--tab", cmd @ ..] => cmd,
                    cmd => cmd,
                };
                self.api_new(me, cmd)
            }
            [c, ..] => Reply::err(format!("`pmux {c}` needs the pmux window open (terminal commands work without it)")),
            [] => Reply::err("no command"),
        }
    }

    /// Type text, then Enter a moment later so agents don't take it as part of a paste.
    fn send_text(&mut self, id: u32, text: &str) {
        let Some(t) = self.terms.get_mut(&id) else { return };
        t.write(text.as_bytes());
        if let Ok(mut f) = t.master.try_clone() {
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(80));
                let _ = f.write_all(b"\r");
            });
        }
    }

    /// `pmux new`: a terminal beside the caller (same folder and size); the next window shows it
    /// in a new tab.
    fn api_new(&mut self, me: Option<u32>, cmd: &[&str]) -> crate::api::Reply {
        use crate::api::Reply;
        let Some(t) = me.and_then(|id| self.terms.get(&id)) else {
            return Reply::err("`pmux new` from outside a pane needs the pmux window open");
        };
        let id = self.next_id;
        let mut s = t.spawn.clone();
        s.rows = t.info.rows;
        s.cols = t.info.cols;
        for (k, v) in &mut s.env {
            if k == "PMUX_PANE" {
                *v = format!("%{id}");
            }
        }
        if let Err(e) = self.spawn(id, s) {
            return Reply::err(e);
        }
        if !cmd.is_empty() {
            if let Some(t) = self.terms.get_mut(&id) {
                t.write(format!("{}\r", cmd.join(" ")).as_bytes());
            }
        }
        Reply::ok(format!("%{id}"))
    }
}
