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
    /// Claude model for the prompt (`claude --model <model>`), e.g. `sonnet`.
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

pub enum What {
    /// Asked of Claude Code, with the model to use (Claude Code's default when `None`).
    Prompt(String, Option<String>),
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
            What::Prompt(p, _) => ("md", p),
        };
        let dir = crate::config::state_dir().join("jobs");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let slug: String = self.name.chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
        let f = dir.join(format!("{slug}.{ext}"));
        std::fs::write(&f, body).map_err(|e| format!("{}: {e}", crate::config::tilde(&f)))?;
        let q = quote(&f.display().to_string());
        Ok(match &self.what {
            What::Prompt(_, None) => format!("claude \"$(cat {q})\""),
            What::Prompt(_, Some(m)) => format!("claude --model {} \"$(cat {q})\"", quote(m)),
            What::Command(_) => format!("source {q}"),
        })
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
        let what = match (j.prompt, j.command) {
            (Some(p), None) => What::Prompt(p.trim().to_string(), j.model),
            (None, Some(_)) if j.model.is_some() => return Err(bad("model is for a prompt, not a command".into())),
            (None, Some(c)) => What::Command(c.trim().to_string()),
            _ => return Err(bad("give it a prompt or a command (one of them)".into())),
        };
        let line = starts.get(jobs.len()).copied().unwrap_or(0);
        jobs.push(Job { schedule, dir: crate::config::expand(&j.dir), what, enabled: j.enabled, name: j.name, line });
    }
    Ok(jobs)
}

/// `s` as one single-quoted shell word.
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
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
        "\n[[job]]\nname = \"{name}\"\n# minute hour day month weekday (local time): 08:00 on weekdays\nschedule = \"0 8 * * 1-5\"\ndir = \"{dir}\"\nprompt = \"\"\"\nDescribe the task for Claude here.\n\"\"\"\n# model = \"sonnet\"  # Claude model for the prompt (default: Claude Code's)\n# Or instead of a prompt, any shell command:\n# command = \"make check\"\n# enabled = false  # keep it, but don't run it\n"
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
        assert!(matches!(&j[0].what, What::Prompt(p, None) if p == "It's \\ fine\nok"));
        assert!(j[0].enabled && !j[1].enabled);
        assert!(matches!(&j[1].what, What::Command(c) if c == "make"));
        assert_eq!((j[0].line, j[1].line), (0, 9));
        assert_eq!(quote("/a/it's"), r"'/a/it'\''s'");
        assert!(parse("[[job]]\nname=\"x\"\nschedule=\"@daily\"\ndir=\"/\"\n").is_err());
        assert!(parse("[[job]]\nname=\"x\"\nschedule=\"nope\"\ndir=\"/\"\ncommand=\"a\"\n").is_err());
        assert!(parse(&format!("{HEADER}{}", template("~/x", "new job"))).is_ok());
        let m = parse("[[job]]\nname=\"x\"\nschedule=\"@daily\"\ndir=\"/\"\nprompt=\"hi\"\nmodel=\"sonnet\"\n").unwrap();
        assert!(matches!(&m[0].what, What::Prompt(_, Some(s)) if s == "sonnet"));
        assert!(parse("[[job]]\nname=\"x\"\nschedule=\"@daily\"\ndir=\"/\"\ncommand=\"a\"\nmodel=\"sonnet\"\n").is_err());

        let t = "# top\n[[job]]\nname = \"a\" # keep\nschedule = \"@daily\"\ndir = \"/\"\ncommand = \"x\"\n";
        let off = set_enabled(t, "a", false).unwrap();
        assert!(off.starts_with("# top\n") && off.contains("# keep") && !parse(&off).unwrap()[0].enabled);
        assert_eq!(set_enabled(&off, "a", true).unwrap(), t);
        assert!(set_enabled(t, "b", true).is_err());
    }
}
