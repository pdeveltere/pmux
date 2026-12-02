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
    /// Asked of the agent: `claude '<prompt>'`.
    prompt: Option<String>,
    /// Agent the prompt is asked of: `claude` (default), `codex`, `opencode`, or any command that
    /// takes the prompt as its last argument.
    agent: Option<String>,
    /// Model for the prompt (`<agent> --model <model>`), e.g. `sonnet`. Only for claude and codex.
    model: Option<String>,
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
    pub what: What,
    pub enabled: bool,
    /// Where it starts in `jobs.toml` (0-based line).
    pub line: usize,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Agent {
    Claude,
    Codex,
    Opencode,
    /// Any other command, run with the prompt as its last argument.
    Other(String),
}

impl Agent {
    fn parse(s: &str) -> Agent {
        match s.trim() {
            "claude" => Agent::Claude,
            "codex" => Agent::Codex,
            "opencode" => Agent::Opencode,
            c => Agent::Other(c.to_string()),
        }
    }
}

pub enum What {
    /// Asked of an agent, with the model to use (the agent's default when `None`).
    Prompt(String, Agent, Option<String>),
    /// A shell command.
    Command(String),
}

/// Longest line typed into a new shell as is. Input that arrives before the shell has set up the
/// terminal waits in the tty's line buffer, which holds about 1 KB (`MAX_CANON` on macOS): a longer
/// line is cut off and its Enter lost. Anything longer runs from a file.
const TYPED_MAX: usize = 400;

impl Job {
    /// The line to type into the new tab's shell. A prompt goes in a file first, so the line
    /// stays short.
    pub fn line(&self) -> Result<String, String> {
        let (ext, body) = match &self.what {
            What::Command(c) if c.len() <= TYPED_MAX => return Ok(c.clone()),
            What::Command(c) => ("sh", c),
            What::Prompt(p, ..) => ("md", p),
        };
        let dir = crate::config::state_dir().join("jobs");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let f = dir.join(format!("{}.{ext}", slug(&self.name)));
        std::fs::write(&f, body).map_err(|e| format!("{}: {e}", crate::config::tilde(&f)))?;
        Ok(self.run(&quote(&f.display().to_string())))
    }

    /// The line that runs the job from file `q` (shell-quoted).
    fn run(&self, q: &str) -> String {
        match &self.what {
            What::Prompt(_, Agent::Opencode, _) => format!("opencode --prompt \"$(cat {q})\""),
            What::Prompt(_, Agent::Other(c), _) => format!("{c} \"$(cat {q})\""),
            What::Prompt(_, a, m) => {
                let bin = if *a == Agent::Codex { "codex" } else { "claude" };
                let model = m.as_ref().map(|m| format!(" --model {}", quote(m))).unwrap_or_default();
                format!("{bin}{model} \"$(cat {q})\"")
            }
            What::Command(_) => format!("source {q}"),
        }
    }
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
    let starts: Vec<usize> =
        s.lines().enumerate().filter(|(_, l)| l.trim_start().starts_with("[[job]]")).map(|(i, _)| i).collect();
    let mut jobs: Vec<Job> = Vec::new();
    for j in f.job {
        let bad = |m: String| format!("jobs.toml, job '{}': {m}", j.name);
        if jobs.iter().any(|o| o.name == j.name) {
            return Err(bad("the name is used twice".into()));
        }
        let schedule = Cron::parse(&j.schedule).map_err(bad)?;
        let agent = j.agent.as_deref().map_or(Agent::Claude, Agent::parse);
        let what = match (j.prompt, j.command) {
            (Some(_), None) if agent == Agent::Other(String::new()) => return Err(bad("agent is empty".into())),
            (Some(_), None) if agent == Agent::Opencode && j.model.is_some() => {
                return Err(bad("opencode takes no model: set it in opencode's config".into()));
            }
            (Some(_), None) if matches!(agent, Agent::Other(_)) && j.model.is_some() => {
                return Err(bad("model is for claude and codex: put it in the agent's command".into()));
            }
            (Some(p), None) => What::Prompt(p.trim().to_string(), agent, j.model),
            (None, Some(_)) if j.model.is_some() || j.agent.is_some() => {
                return Err(bad("agent and model are for a prompt, not a command".into()));
            }
            (None, Some(c)) => What::Command(c.trim().to_string()),
            _ => return Err(bad("give it a prompt or a command (one of them)".into())),
        };
        let line = starts.get(jobs.len()).copied().unwrap_or(0);
        jobs.push(Job { schedule, dir: crate::config::expand(&j.dir), what, enabled: j.enabled, name: j.name, line });
    }
    Ok(jobs)
}

/// Job `name` as a file name.
fn slug(name: &str) -> String {
    name.chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect()
}

/// `s` as one single-quoted shell word.
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// A job's runs: when it last ran (or was first seen, so adding one doesn't run it at once),
/// the terminal it ran in, and its past runs.
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Run {
    pub last: i64,
    #[serde(default)]
    pub pane: Option<u32>,
    /// Oldest first, at most `HISTORY`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub past: Vec<Past>,
}

/// One run of a job.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct Past {
    pub at: i64,
    /// Its terminal, while it may still be open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<u32>,
    /// What its terminal showed when it closed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log: Option<PathBuf>,
    /// Why it couldn't start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Runs kept per job; older ones and their logs are dropped.
const HISTORY: usize = 50;

impl Run {
    /// Add a run, dropping the oldest (and its log) past `HISTORY`.
    pub fn record(&mut self, p: Past) {
        self.last = p.at;
        self.pane = p.pane;
        self.past.push(p);
        let extra = self.past.len().saturating_sub(HISTORY);
        for old in self.past.drain(..extra) {
            if let Some(l) = old.log {
                let _ = std::fs::remove_file(l);
            }
        }
    }
}

/// Save what terminal `pane` of job `name`'s run showed, now that it closed: `text` goes to a log
/// file next to the state. The run it belongs to, if any.
pub fn closed(runs: &mut HashMap<String, Run>, pane: u32, text: &str) -> Option<String> {
    let (name, past) = runs
        .iter_mut()
        .find_map(|(n, r)| Some((n, r.past.iter_mut().rev().find(|p| p.pane == Some(pane) && p.log.is_none())?)))?;
    let dir = crate::config::state_dir().join("jobs/logs").join(slug(name));
    let f = dir.join(format!("{}.log", past.at));
    if std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&f, text)).is_ok() {
        past.log = Some(f);
    }
    past.pane = None;
    Some(name.clone())
}

fn state_path() -> PathBuf {
    crate::config::state_dir().join("jobs.json")
}

pub fn load_runs() -> HashMap<String, Run> {
    let mut runs: HashMap<String, Run> =
        std::fs::read(state_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    // From before runs were kept: the last one starts the history.
    for r in runs.values_mut().filter(|r| r.past.is_empty() && r.pane.is_some()) {
        r.past.push(Past { at: r.last, pane: r.pane, ..Past::default() });
    }
    runs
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

/// `jobs.toml` with job `name` turned on or off, the rest of the file kept as it is. On is the
/// default, so turning a job on drops its `enabled` line.
pub fn set_enabled(text: &str, name: &str, on: bool) -> Result<String, String> {
    let mut doc: toml_edit::DocumentMut =
        text.parse().map_err(|e: toml_edit::TomlError| format!("jobs.toml: {}", e.message()))?;
    let job = doc
        .get_mut("job")
        .and_then(|j| j.as_array_of_tables_mut())
        .and_then(|a| a.iter_mut().find(|t| t.get("name").and_then(|n| n.as_str()) == Some(name)))
        .ok_or_else(|| format!("jobs.toml has no job '{name}'"))?;
    if on {
        job.remove("enabled");
    } else {
        job.insert("enabled", toml_edit::value(false));
    }
    Ok(doc.to_string())
}

/// A job for `dir` to fill in, appended to `jobs.toml` by "New job here…".
pub fn template(dir: &str, name: &str) -> String {
    format!(
        "\n[[job]]\nname = \"{name}\"\n# minute hour day month weekday (local time): 08:00 on weekdays\nschedule = \"0 8 * * 1-5\"\ndir = \"{dir}\"\nprompt = \"\"\"\nDescribe the task for the agent here.\n\"\"\"\n# agent = \"codex\"  # claude (default), codex, opencode, or any command taking the prompt last\n# model = \"sonnet\"  # model for the prompt (default: the agent's; claude and codex only)\n# Or instead of a prompt, any shell command:\n# command = \"make check\"\n# enabled = false  # keep it, but don't run it\n"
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
        assert!(matches!(&j[0].what, What::Prompt(p, Agent::Claude, None) if p == "It's \\ fine\nok"));
        assert!(j[0].enabled && !j[1].enabled);
        assert!(matches!(&j[1].what, What::Command(c) if c == "make"));
        assert_eq!((j[0].line, j[1].line), (0, 9));
        assert_eq!(quote("/a/it's"), r"'/a/it'\''s'");
        assert!(parse("[[job]]\nname=\"x\"\nschedule=\"@daily\"\ndir=\"/\"\n").is_err());
        assert!(parse("[[job]]\nname=\"x\"\nschedule=\"nope\"\ndir=\"/\"\ncommand=\"a\"\n").is_err());
        assert!(parse(&format!("{HEADER}{}", template("~/x", "new job"))).is_ok());
        let m =
            parse("[[job]]\nname=\"x\"\nschedule=\"@daily\"\ndir=\"/\"\nprompt=\"hi\"\nmodel=\"sonnet\"\n").unwrap();
        assert!(matches!(&m[0].what, What::Prompt(_, Agent::Claude, Some(s)) if s == "sonnet"));
        let job = |extra: &str| parse(&format!("[[job]]\nname=\"x\"\nschedule=\"@daily\"\ndir=\"/\"\n{extra}"));
        let c = job("prompt=\"hi\"\nagent=\"codex\"\nmodel=\"gpt-5\"\n").unwrap();
        assert!(matches!(&c[0].what, What::Prompt(_, Agent::Codex, Some(m)) if m == "gpt-5"));
        assert!(c[0].run("'f'") == "codex --model 'gpt-5' \"$(cat 'f')\"");
        let o = job("prompt=\"hi\"\nagent=\"opencode\"\n").unwrap();
        assert!(o[0].run("'f'") == "opencode --prompt \"$(cat 'f')\"");
        assert!(job("prompt=\"hi\"\nagent=\"opencode\"\nmodel=\"x\"\n").is_err());
        let g = job("prompt=\"hi\"\nagent=\"gemini -m flash\"\n").unwrap();
        assert!(g[0].run("'f'") == "gemini -m flash \"$(cat 'f')\"");
        assert!(job("prompt=\"hi\"\nagent=\"gemini\"\nmodel=\"flash\"\n").is_err());
        assert!(job("prompt=\"hi\"\nagent=\" \"\n").is_err());
        assert!(job("command=\"a\"\nagent=\"codex\"\n").is_err());
        assert!(
            parse("[[job]]\nname=\"x\"\nschedule=\"@daily\"\ndir=\"/\"\ncommand=\"a\"\nmodel=\"sonnet\"\n").is_err()
        );

        let mut r = Run::default();
        for at in 0..HISTORY as i64 + 2 {
            r.record(Past { at, pane: Some(at as u32), ..Past::default() });
        }
        assert_eq!((r.past.len(), r.past[0].at, r.last, r.pane), (HISTORY, 2, HISTORY as i64 + 1, Some(51)));

        let t = "# top\n[[job]]\nname = \"a\" # keep\nschedule = \"@daily\"\ndir = \"/\"\ncommand = \"x\"\n";
        let off = set_enabled(t, "a", false).unwrap();
        assert!(off.starts_with("# top\n") && off.contains("# keep") && !parse(&off).unwrap()[0].enabled);
        assert_eq!(set_enabled(&off, "a", true).unwrap(), t);
        assert!(set_enabled(t, "b", true).is_err());
    }
}
