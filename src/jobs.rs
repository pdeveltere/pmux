//! Scheduled jobs: commands or agent prompts pmux runs on a cron schedule, each in a new tab of
//! its folder. Defined in `~/.pmux/jobs.toml` (yours, not a repo's: cloning a repo mustn't
//! schedule anything); when each last ran is kept in the state dir.
use crate::cron::Cron;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Deserialize)]
struct File {
    #[serde(default)]
    job: Vec<JobCfg>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobCfg {
    name: String,
    schedule: String,
    dir: String,
    /// Asked of Claude Code: `claude '<prompt>'`.
    prompt: Option<String>,
    /// Or any shell command.
    command: Option<String>,
    #[serde(default = "yes")]
    enabled: bool,
}

fn yes() -> bool {
    true
}

pub struct Job {
    pub name: String,
    pub schedule: Cron,
    pub dir: PathBuf,
    /// The line typed into the new tab's shell.
    pub cmd: String,
    pub enabled: bool,
}

pub fn path() -> PathBuf {
    crate::config::home().join(".pmux/jobs.toml")
}

/// The jobs in `jobs.toml` (none when it doesn't exist), or why it can't be used.
pub fn load() -> Result<Vec<Job>, String> {
    match std::fs::read_to_string(path()) {
        Ok(s) => parse(&s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("jobs.toml: {e}")),
    }
}

fn parse(s: &str) -> Result<Vec<Job>, String> {
    let f: File = toml::from_str(s).map_err(|e| format!("jobs.toml: {}", e.message()))?;
    let mut jobs: Vec<Job> = Vec::new();
    for j in f.job {
        let bad = |m: String| format!("jobs.toml, job '{}': {m}", j.name);
        if jobs.iter().any(|o| o.name == j.name) {
            return Err(bad("the name is used twice".into()));
        }
        let schedule = Cron::parse(&j.schedule).map_err(bad)?;
        let cmd = match (j.prompt, j.command) {
            (Some(p), None) => format!("claude {}", quote(p.trim())),
            (None, Some(c)) => c.trim().replace('\n', " "),
            _ => return Err(bad("give it a prompt or a command (one of them)".into())),
        };
        jobs.push(Job { schedule, dir: crate::config::expand(&j.dir), cmd, enabled: j.enabled, name: j.name });
    }
    Ok(jobs)
}

/// `s` as one shell word, `$'…'` quoting so newlines survive being typed into the shell.
fn quote(s: &str) -> String {
    let mut q = String::from("$'");
    for c in s.chars() {
        match c {
            '\\' => q.push_str("\\\\"),
            '\'' => q.push_str("\\'"),
            '\n' => q.push_str("\\n"),
            '\t' => q.push_str("\\t"),
            c => q.push(c),
        }
    }
    q.push('\'');
    q
}

/// A job's runs: when it last ran (or was first seen, so adding one doesn't run it at once) and
/// the terminal it ran in.
#[derive(Serialize, Deserialize, Clone, Copy, Default)]
pub struct Run {
    pub last: i64,
    #[serde(default)]
    pub pane: Option<u32>,
}

fn state_path() -> PathBuf {
    crate::config::state_dir().join("jobs.json")
}

pub fn load_runs() -> HashMap<String, Run> {
    std::fs::read(state_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save_runs(r: &HashMap<String, Run>) {
    let p = state_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = p.with_extension("json.tmp");
    if std::fs::write(&tmp, crate::util::json(r)).is_ok() {
        let _ = std::fs::rename(&tmp, &p);
    }
}

/// A job for `dir` to fill in, appended to `jobs.toml` by "New job here…".
pub fn template(dir: &str, name: &str) -> String {
    format!(
        "\n[[job]]\nname = \"{name}\"\n# minute hour day month weekday (local time): 08:00 on weekdays\nschedule = \"0 8 * * 1-5\"\ndir = \"{dir}\"\nprompt = \"\"\"\nDescribe the task for Claude here.\n\"\"\"\n# Or instead of a prompt, any shell command:\n# command = \"make check\"\n# enabled = false  # keep it, but don't run it\n"
    )
}

/// What `jobs.toml` starts with.
pub const HEADER: &str = "# Scheduled jobs: pmux runs each in a new tab of its folder, on its schedule, while pmux is open\n# (a run missed while it was closed happens when it opens again). Save to apply.\n";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_jobs() {
        let j = parse(
            "[[job]]\nname = \"check\"\nschedule = \"0 8 * * 1-5\"\ndir = \"/tmp\"\nprompt = \"\"\"\nIt's \\\\ fine\nok\n\"\"\"\n\n[[job]]\nname = \"b\"\nschedule = \"@hourly\"\ndir = \"/tmp\"\ncommand = \"make\"\nenabled = false\n",
        )
        .unwrap();
        assert_eq!(j[0].cmd, "claude $'It\\'s \\\\ fine\\nok'");
        assert!(j[0].enabled && !j[1].enabled);
        assert_eq!(j[1].cmd, "make");
        assert!(parse("[[job]]\nname=\"x\"\nschedule=\"@daily\"\ndir=\"/\"\n").is_err());
        assert!(parse("[[job]]\nname=\"x\"\nschedule=\"nope\"\ndir=\"/\"\ncommand=\"a\"\n").is_err());
        assert!(parse(&format!("{HEADER}{}", template("~/x", "new job"))).is_ok());
    }
}
