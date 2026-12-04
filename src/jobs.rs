//! Scheduled jobs: commands or agent prompts pmux runs on a cron schedule, each in a new tab of
//! its folder. Each is a file in `~/.pmux/jobs/`, named after the job (yours, not a repo's:
//! cloning a repo mustn't schedule anything); when each last ran is kept in the state dir.
use crate::cron::Cron;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobCfg {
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
    /// Its file, `<name>.toml` in `dir()`.
    pub file: PathBuf,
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

/// Where the jobs' files are.
pub fn dir() -> PathBuf {
    crate::config::home().join(".pmux/jobs")
}

/// The file job `name` is kept in.
pub fn file(name: &str) -> PathBuf {
    dir().join(format!("{name}.toml"))
}

/// The jobs in `dir()`, by file name (none when it doesn't exist), or why one can't be used.
pub fn load() -> Result<Vec<Job>, String> {
    let d = dir();
    let entries = match std::fs::read_dir(&d) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{}: {e}", crate::config::tilde(&d))),
    };
    let mut files: Vec<PathBuf> =
        entries.filter_map(|e| Some(e.ok()?.path())).filter(|p| p.extension().is_some_and(|x| x == "toml")).collect();
    files.sort();
    files
        .into_iter()
        .map(|f| {
            let s = std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", crate::config::tilde(&f)))?;
            parse(&f, &s)
        })
        .collect()
}

/// Job file `file` holding `s`: the job is named after the file.
fn parse(file: &Path, s: &str) -> Result<Job, String> {
    let name = file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let bad = |m: String| format!("jobs/{name}.toml: {m}");
    let j: JobCfg = toml::from_str(s).map_err(|e| bad(e.message().to_string()))?;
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
    Ok(Job { schedule, dir: crate::config::expand(&j.dir), what, enabled: j.enabled, name, file: file.to_path_buf() })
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
    /// What it made for you to look at, handed over with `pmux result`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub results: Vec<Output>,
}

/// A run's result: a page or file it made, or a link to one.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Output {
    Url(String),
    File(PathBuf),
}

/// Runs kept per job; older ones and their logs are dropped.
const HISTORY: usize = 50;
/// Runs listed under an open job until you ask for the older ones.
pub const SHOWN: usize = 5;

impl Run {
    /// Add a run, dropping old ones (and their logs) past `HISTORY`: the oldest without a result,
    /// or the oldest when all have one.
    pub fn record(&mut self, p: Past) {
        self.last = p.at;
        self.pane = p.pane;
        self.past.push(p);
        let kept = results_dir();
        while self.past.len() > HISTORY {
            // Runs that handed over nothing go first: a job that runs every minute keeps its results.
            let n = self.past.len() - 1;
            let k = self.past[..n].iter().position(|p| p.results.is_empty()).unwrap_or(0);
            drop_files(self.past.remove(k), &kept);
        }
    }

    /// Forget run `k`, with its log and the text results kept for it. Its terminal stays open.
    pub fn remove(&mut self, k: usize) {
        if k < self.past.len() {
            drop_files(self.past.remove(k), &results_dir());
        }
    }
}

/// Delete a forgotten run's log, and its results pmux kept (those under `kept`).
fn drop_files(old: Past, kept: &Path) {
    if let Some(l) = old.log {
        let _ = std::fs::remove_file(l);
    }
    for o in old.results {
        match o {
            Output::File(f) if f.starts_with(kept) => {
                let _ = std::fs::remove_file(f);
            }
            _ => {}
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

/// Where text handed over with `pmux result --text` is kept.
fn results_dir() -> PathBuf {
    crate::config::state_dir().join("jobs/results")
}

/// Add a result to the run in terminal `pane`: `what` is a URL or an absolute path, or with
/// `text` the result itself, kept in a file. The job's name.
pub fn add_result(runs: &mut HashMap<String, Run>, pane: u32, what: &str, text: bool) -> Result<String, String> {
    let (name, past) = runs
        .iter_mut()
        .find_map(|(n, r)| Some((n, r.past.iter_mut().rev().find(|p| p.pane == Some(pane))?)))
        .ok_or("not in a job's terminal")?;
    let out = if text {
        let dir = results_dir().join(slug(name));
        let f = dir.join(format!("{}-{}.txt", past.at, past.results.len() + 1));
        std::fs::create_dir_all(&dir)
            .and_then(|()| std::fs::write(&f, what))
            .map_err(|e| format!("{}: {e}", crate::config::tilde(&f)))?;
        Output::File(f)
    } else if what.starts_with("http://") || what.starts_with("https://") {
        Output::Url(what.to_string())
    } else {
        let f = PathBuf::from(what);
        if !f.is_absolute() || !f.exists() {
            return Err(format!("no file {what}"));
        }
        Output::File(f)
    };
    if !past.results.contains(&out) {
        past.results.push(out);
    }
    Ok(name.clone())
}

/// Drop job `name`'s runs, with the logs and text results kept for them.
pub fn forget(runs: &mut HashMap<String, Run>, name: &str) {
    runs.remove(name);
    let _ = std::fs::remove_dir_all(crate::config::state_dir().join("jobs/logs").join(slug(name)));
    let _ = std::fs::remove_dir_all(results_dir().join(slug(name)));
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

/// Job file `text` with the job turned on or off, the rest of the file kept as it is. On is the
/// default, so turning a job on drops its `enabled` line.
pub fn set_enabled(text: &str, on: bool) -> Result<String, String> {
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| e.message().to_string())?;
    if on {
        doc.remove("enabled");
    } else {
        doc.insert("enabled", toml_edit::value(false));
    }
    Ok(doc.to_string())
}

/// A job for `dir` to fill in, the file "New job…" makes.
pub fn template(dir: &str) -> String {
    format!(
        "# A scheduled job, named after this file: pmux runs it in a new tab of its folder, on its schedule, while\n# pmux is open (a run missed while it was closed happens when it opens again). Save to apply.\n\n# minute hour day month weekday (local time): 08:00 on weekdays\nschedule = \"0 8 * * 1-5\"\ndir = \"{dir}\"\nprompt = \"\"\"\nDescribe the task for the agent here.\n\"\"\"\n# agent = \"codex\"  # claude (default), codex, opencode, or any command taking the prompt last\n# model = \"sonnet\"  # model for the prompt (default: the agent's; claude and codex only)\n# Or instead of a prompt, any shell command:\n# command = \"make check\"\n# enabled = false  # keep it, but don't run it\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(s: &str) -> Result<Job, String> {
        parse(Path::new("/j/check.toml"), s)
    }

    #[test]
    fn a_run_can_be_removed() {
        let mut r = Run::default();
        for at in 1..=3 {
            r.record(Past { at, ..Past::default() });
        }
        r.remove(1);
        r.remove(9);
        assert_eq!(r.past.iter().map(|p| p.at).collect::<Vec<_>>(), [1, 3]);
    }

    #[test]
    fn runs_with_results_outlive_the_rest() {
        let mut r = Run::default();
        let url = || vec![Output::Url("https://x.org".into())];
        r.record(Past { at: 0, results: url(), ..Past::default() });
        for at in 1..=HISTORY as i64 + 5 {
            r.record(Past { at, ..Past::default() });
        }
        assert_eq!(r.past.len(), HISTORY);
        assert_eq!(r.past[0].at, 0);
        assert_eq!(r.past.last().unwrap().at, HISTORY as i64 + 5);
    }

    #[test]
    fn results_go_to_the_run_in_the_pane() {
        let mut runs = HashMap::new();
        let mut r = Run::default();
        r.record(Past { at: 1, pane: Some(7), ..Past::default() });
        r.record(Past { at: 2, pane: Some(9), ..Past::default() });
        runs.insert("brief".to_string(), r);
        assert_eq!(add_result(&mut runs, 9, "https://x.org/p", false), Ok("brief".into()));
        assert_eq!(add_result(&mut runs, 9, "https://x.org/p", false), Ok("brief".into()));
        assert_eq!(add_result(&mut runs, 9, "/", false), Ok("brief".into()));
        let past = &runs["brief"].past;
        assert!(past[0].results.is_empty());
        assert_eq!(past[1].results, [Output::Url("https://x.org/p".into()), Output::File("/".into())]);
        assert!(add_result(&mut runs, 9, "/no/such/file", false).is_err());
        assert!(add_result(&mut runs, 9, "relative.html", false).is_err());
        assert!(add_result(&mut runs, 3, "https://x.org", false).is_err());
    }

    #[test]
    fn parses_jobs() {
        let j =
            job("schedule = \"0 8 * * 1-5\"\ndir = \"/tmp\"\nprompt = \"\"\"\nIt's \\\\ fine\nok\n\"\"\"\n").unwrap();
        assert!(matches!(&j.what, What::Prompt(p, Agent::Claude, None) if p == "It's \\ fine\nok"));
        assert!(j.enabled && j.name == "check" && j.file == Path::new("/j/check.toml"));
        let b = job("schedule = \"@hourly\"\ndir = \"/tmp\"\ncommand = \"make\"\nenabled = false\n").unwrap();
        assert!(!b.enabled && matches!(&b.what, What::Command(c) if c == "make"));
        assert_eq!(quote("/a/it's"), r"'/a/it'\''s'");
        assert!(job("schedule=\"@daily\"\ndir=\"/\"\n").is_err());
        assert!(job("schedule=\"nope\"\ndir=\"/\"\ncommand=\"a\"\n").is_err());
        assert!(job("name=\"x\"\nschedule=\"@daily\"\ndir=\"/\"\ncommand=\"a\"\n").is_err());
        assert!(job(&template("~/x")).is_ok());
        let with = |extra: &str| job(&format!("schedule=\"@daily\"\ndir=\"/\"\n{extra}"));
        let m = with("prompt=\"hi\"\nmodel=\"sonnet\"\n").unwrap();
        assert!(matches!(&m.what, What::Prompt(_, Agent::Claude, Some(s)) if s == "sonnet"));
        let c = with("prompt=\"hi\"\nagent=\"codex\"\nmodel=\"gpt-5\"\n").unwrap();
        assert!(matches!(&c.what, What::Prompt(_, Agent::Codex, Some(m)) if m == "gpt-5"));
        assert!(c.run("'f'") == "codex --model 'gpt-5' \"$(cat 'f')\"");
        let o = with("prompt=\"hi\"\nagent=\"opencode\"\n").unwrap();
        assert!(o.run("'f'") == "opencode --prompt \"$(cat 'f')\"");
        assert!(with("prompt=\"hi\"\nagent=\"opencode\"\nmodel=\"x\"\n").is_err());
        let g = with("prompt=\"hi\"\nagent=\"gemini -m flash\"\n").unwrap();
        assert!(g.run("'f'") == "gemini -m flash \"$(cat 'f')\"");
        assert!(with("prompt=\"hi\"\nagent=\"gemini\"\nmodel=\"flash\"\n").is_err());
        assert!(with("prompt=\"hi\"\nagent=\" \"\n").is_err());
        assert!(with("command=\"a\"\nagent=\"codex\"\n").is_err());
        assert!(with("command=\"a\"\nmodel=\"sonnet\"\n").is_err());

        let mut r = Run::default();
        for at in 0..HISTORY as i64 + 2 {
            r.record(Past { at, pane: Some(at as u32), ..Past::default() });
        }
        assert_eq!((r.past.len(), r.past[0].at, r.last, r.pane), (HISTORY, 2, HISTORY as i64 + 1, Some(51)));

        let t = "# top\nschedule = \"@daily\" # keep\ndir = \"/\"\ncommand = \"x\"\n";
        let off = set_enabled(t, false).unwrap();
        assert!(off.starts_with("# top\n") && off.contains("# keep") && !job(&off).unwrap().enabled);
        assert_eq!(set_enabled(&off, true).unwrap(), t);
        assert!(set_enabled("= x", true).is_err());
    }
}
