//! The session saved on disk, so terminals and their agents come back after a restart.
use super::*;

/// Where the background pmux keeps its terminals, so a new one (after a crash, an upgrade or a
/// reboot) can open them again and resume their agents.
fn session_file() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state"));
    base.join("pmux/session.json")
}

#[derive(Serialize, Deserialize, Default)]
struct Saved {
    next_id: u32,
    layout: String,
    terms: Vec<SavedTerm>,
}

#[derive(Serialize, Deserialize)]
struct SavedTerm {
    id: u32,
    /// With `cwd` where the shell was last.
    spawn: Spawn,
    meta: Meta,
    agent: Option<String>,
    argv: Vec<String>,
    session: Option<String>,
}

/// What brings a closed terminal back: the folder its shell was in and, if an agent ran there,
/// the command that resumes its session. From what the background pmux last saved, so the window
/// reads it just before closing the terminal.
pub struct Reopen {
    pub cwd: PathBuf,
    pub cmd: Option<String>,
}

pub fn reopen_info(id: u32) -> Option<Reopen> {
    let saved: Saved = serde_json::from_slice(&std::fs::read(session_file()).ok()?).ok()?;
    let t = saved.terms.into_iter().find(|t| t.id == id)?;
    let cmd = t.agent.as_deref().and_then(|a| resume_cmd(a, &t.argv, t.session.as_deref()));
    Some(Reopen { cwd: t.spawn.cwd, cmd })
}

/// The command that brings an agent back in a new shell, if we know how.
fn resume_cmd(agent: &str, argv: &[String], session: Option<&str>) -> Option<String> {
    match agent {
        "claude" => {
            let argv = if argv.is_empty() { vec!["claude".to_string()] } else { argv.to_vec() };
            Some(crate::import::claude_cmd(&argv, session.map(String::from)))
        }
        _ => None,
    }
}

impl Holder {
    /// Write the terminals to disk (on every change that matters to a restore).
    pub(super) fn save(&mut self) {
        // No hook installed: Claude also records its session id under its pid.
        for t in self.terms.values_mut() {
            if t.session.is_none() && t.info.agent.as_deref() == Some("claude") {
                t.session = crate::import::session_id(i64::from(t.pgid));
            }
        }
        let terms = self
            .terms
            .values()
            .map(|t| {
                let mut spawn = t.spawn.clone();
                if let Some(cwd) = pty::proc_cwd(t.shell) {
                    spawn.cwd = cwd;
                }
                spawn.rows = t.info.rows;
                spawn.cols = t.info.cols;
                SavedTerm {
                    id: t.info.id,
                    spawn,
                    meta: t.info.meta.clone(),
                    agent: t.info.agent.clone(),
                    argv: t.argv.clone(),
                    session: t.session.clone(),
                }
            })
            .collect();
        let s = Saved { next_id: self.next_id, layout: self.layout.clone(), terms };
        let path = session_file();
        let tmp = path.with_extension("tmp");
        let ok = path.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok())
            && std::fs::write(&tmp, crate::util::json(&s)).is_ok()
            && std::fs::rename(&tmp, &path).is_ok();
        if !ok {
            eprintln!("pmux hold: can't save {}", path.display());
        }
    }

    /// Starting up: open the terminals the last background pmux had, and resume their agents.
    pub(super) fn restore(&mut self) {
        let Ok(b) = std::fs::read(session_file()) else { return };
        let Ok(saved) = serde_json::from_slice::<Saved>(&b) else { return };
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        for st in saved.terms {
            let mut spawn = st.spawn;
            if !spawn.cwd.is_dir() {
                spawn.cwd = if spawn.view.is_dir() { spawn.view.clone() } else { home.clone() };
            }
            if let Err(e) = self.spawn(st.id, spawn) {
                eprintln!("pmux hold: restore %{}: {e}", st.id);
                continue;
            }
            let Some(t) = self.terms.get_mut(&st.id) else { continue };
            t.info.meta = st.meta;
            t.session = st.session.clone();
            if let Some(cmd) = st.agent.as_deref().and_then(|a| resume_cmd(a, &st.argv, st.session.as_deref())) {
                t.write(format!("{cmd}\r").as_bytes());
            }
        }
        self.layout = saved.layout;
        self.next_id = self.next_id.max(saved.next_id);
        eprintln!("pmux hold: restored {} terminals", self.terms.len());
    }
}
