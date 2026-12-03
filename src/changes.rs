//! The git panel's data, like Zed's: a checkout's uncommitted changes, their diffs against HEAD,
//! and staging, committing and discarding. Everything here blocks: call it off the UI thread.
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Untracked files bigger than this aren't shown line by line.
const MAX_FILE: u64 = 1 << 20;
/// Most diff lines kept per file.
const MAX_LINES: usize = 20_000;
/// Most folders watched for changes (one open file each).
const MAX_DIRS: usize = 1_000;
/// Git's empty tree: what a repo without commits is diffed against.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// What happened to a file. Order is the order of the panel's sections.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Kind {
    Conflict,
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
}

impl Kind {
    /// The letter Zed and `git status` show for it.
    pub fn letter(self) -> &'static str {
        match self {
            Kind::Conflict => "!",
            Kind::Modified => "M",
            Kind::Added => "A",
            Kind::Deleted => "D",
            Kind::Renamed => "R",
            Kind::Untracked => "U",
        }
    }

    /// The panel section it's listed in.
    pub fn section(self) -> Section {
        match self {
            Kind::Conflict => Section::Conflicts,
            Kind::Untracked => Section::Untracked,
            _ => Section::Tracked,
        }
    }
}

/// A group of the panel's list, in Zed's order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Section {
    Conflicts,
    Tracked,
    Untracked,
}

impl Section {
    pub fn label(self) -> &'static str {
        match self {
            Section::Conflicts => "Conflicts",
            Section::Tracked => "Tracked",
            Section::Untracked => "Untracked",
        }
    }
}

/// How much of a file's change is in the index.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Staged {
    No,
    Partly,
    Yes,
}

/// One changed file.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Entry {
    /// Relative to the checkout's top, `/`-separated.
    pub path: String,
    /// A rename's old path.
    pub from: Option<String>,
    pub kind: Kind,
    pub staged: Staged,
}

impl Entry {
    /// (folder, file name) of its path.
    pub fn split(&self) -> (&str, &str) {
        self.path.rsplit_once('/').unwrap_or(("", &self.path))
    }
}

/// A checkout's uncommitted changes.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Changes {
    /// The checkout's top folder.
    pub top: PathBuf,
    /// Its branch (`@abc1234` when detached).
    pub branch: String,
    pub ahead: u32,
    pub behind: u32,
    /// By section, then path.
    pub entries: Vec<Entry>,
    /// Folders to watch: the top, tracked files' folders, and changed files' folders.
    pub dirs: Vec<PathBuf>,
    /// Changed files that exist, to watch for edits in place.
    pub files: Vec<PathBuf>,
}

impl Changes {
    pub fn staged_count(&self) -> usize {
        self.entries.iter().filter(|e| e.staged != Staged::No).count()
    }

    pub fn entry(&self, path: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.path == path)
    }
}

fn git(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.arg("-C").arg(dir).arg("--no-optional-locks");
    c
}

/// Run `git -C dir args…`: stdout, or the last line of stderr.
fn run(dir: &Path, args: &[&str]) -> Result<String, String> {
    let o = git(dir).args(args).output().map_err(|e| e.to_string())?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).into())
    } else {
        let e = String::from_utf8_lossy(&o.stderr);
        Err(e.trim().lines().last().unwrap_or("git failed").to_string())
    }
}

/// The checkout holding `dir`, if it's in one.
pub fn top(dir: &Path) -> Option<PathBuf> {
    let t = run(dir, &["rev-parse", "--show-toplevel"]).ok()?;
    let t = PathBuf::from(t.trim());
    Some(fs::canonicalize(&t).unwrap_or(t))
}

/// The uncommitted changes of the checkout holding `dir`; `None` when it isn't in one.
pub fn changes(dir: &Path) -> Option<Changes> {
    let top = top(dir)?;
    let out = run(&top, &["status", "--porcelain=v1", "-z", "--branch", "-uall"]).ok()?;
    let mut ch = parse_status(&out);
    ch.top = top;
    let mut dirs: Vec<PathBuf> = vec![ch.top.clone()];
    if let Ok(files) = run(&ch.top, &["ls-files", "-z"]) {
        let mut seen = std::collections::HashSet::new();
        for f in files.split('\0') {
            if let Some((d, _)) = f.rsplit_once('/') {
                if seen.insert(d) {
                    dirs.push(ch.top.join(d));
                }
            }
        }
    }
    for e in &ch.entries {
        let p = ch.top.join(&e.path);
        if let Some(d) = p.parent() {
            dirs.push(d.to_path_buf());
        }
        if p.is_file() {
            ch.files.push(p);
        }
    }
    dirs.sort();
    dirs.dedup();
    dirs.truncate(MAX_DIRS);
    ch.dirs = dirs;
    Some(ch)
}

/// `git status --porcelain=v1 -z --branch` output → branch and entries (no `top`, no `dirs`).
fn parse_status(out: &str) -> Changes {
    let mut ch = Changes::default();
    let mut recs = out.split('\0');
    while let Some(r) = recs.next() {
        if let Some(b) = r.strip_prefix("## ") {
            parse_branch(b, &mut ch);
            continue;
        }
        if r.len() < 4 {
            continue;
        }
        let (x, y) = (r.as_bytes()[0], r.as_bytes()[1]);
        let path = r[3..].to_string();
        // A rename's or copy's source follows as a record of its own.
        let from =
            if x == b'R' || x == b'C' || y == b'R' || y == b'C' { recs.next().map(str::to_string) } else { None };
        let kind = match (x, y) {
            (b'?', b'?') => Kind::Untracked,
            (b'!', b'!') => continue,
            (b'U', _) | (_, b'U') | (b'A', b'A') | (b'D', b'D') => Kind::Conflict,
            (b'R', _) | (_, b'R') => Kind::Renamed,
            (b'A' | b'C', _) => Kind::Added,
            (b'D', _) | (_, b'D') => Kind::Deleted,
            _ => Kind::Modified,
        };
        let staged = match (x, y) {
            _ if matches!(kind, Kind::Untracked | Kind::Conflict) => Staged::No,
            (b' ', _) => Staged::No,
            (_, b' ') => Staged::Yes,
            _ => Staged::Partly,
        };
        ch.entries.push(Entry { path, from, kind, staged });
    }
    ch.entries.sort_by(|a, b| (a.kind.section(), &a.path).cmp(&(b.kind.section(), &b.path)));
    ch
}

/// `main...origin/main [ahead 1, behind 2]`, `HEAD (no branch)`, `No commits yet on main`.
fn parse_branch(b: &str, ch: &mut Changes) {
    let b = b.strip_prefix("No commits yet on ").or_else(|| b.strip_prefix("Initial commit on ")).unwrap_or(b);
    let (name, rest) = b.split_once("...").unwrap_or((b.split(' ').next().unwrap_or(b), ""));
    ch.branch = if name == "HEAD" { "detached".into() } else { name.to_string() };
    if let Some(i) = rest.find('[') {
        for part in rest[i + 1..].trim_end_matches(']').split(", ") {
            if let Some(n) = part.strip_prefix("ahead ") {
                ch.ahead = n.parse().unwrap_or(0);
            } else if let Some(n) = part.strip_prefix("behind ") {
                ch.behind = n.parse().unwrap_or(0);
            }
        }
    }
}

// ---- diffs ----

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LineKind {
    Context,
    Add,
    Del,
}

/// One line of a diff, with its line numbers (1-based) on the old and new side.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Line {
    pub kind: LineKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

/// One file's change against HEAD.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FileDiff {
    pub entry: Entry,
    /// Hunks, each a run of lines.
    pub hunks: Vec<Vec<Line>>,
    pub added: usize,
    pub removed: usize,
    /// Why there are no lines to show (binary, too big), if so.
    pub note: Option<String>,
}

/// Diffs of `entries` (from `changes`) against HEAD, staged and unstaged together, in order.
pub fn diffs(top: &Path, entries: &[Entry]) -> Vec<FileDiff> {
    let base = if run(top, &["rev-parse", "--verify", "-q", "HEAD"]).is_ok() { "HEAD" } else { EMPTY_TREE };
    let n = std::thread::available_parallelism().map_or(4, std::num::NonZero::get).min(8);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let out: std::sync::Mutex<Vec<(usize, FileDiff)>> = std::sync::Mutex::default();
    std::thread::scope(|s| {
        for _ in 0..n.min(entries.len()) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(e) = entries.get(i) else { return };
                let d = file_diff(top, base, e);
                out.lock().unwrap().push((i, d));
            });
        }
    });
    let mut v = out.into_inner().unwrap();
    v.sort_unstable_by_key(|(i, _)| *i);
    v.into_iter().map(|(_, d)| d).collect()
}

fn file_diff(top: &Path, base: &str, e: &Entry) -> FileDiff {
    let mut d = FileDiff { entry: e.clone(), hunks: vec![], added: 0, removed: 0, note: None };
    if e.kind == Kind::Untracked {
        return untracked(top, d);
    }
    let mut args = vec!["diff", base, "--no-color", "--no-ext-diff", "-M", "-U3", "--"];
    if let Some(f) = &e.from {
        args.push(f);
    }
    args.push(&e.path);
    match run(top, &args) {
        Ok(out) => parse_diff(&out, &mut d),
        Err(err) => d.note = Some(err),
    }
    d
}

/// A file git doesn't know yet: all of it is added.
fn untracked(top: &Path, mut d: FileDiff) -> FileDiff {
    let p = top.join(&d.entry.path);
    let Ok(meta) = fs::metadata(&p) else {
        d.note = Some("can't read it".into());
        return d;
    };
    if meta.is_dir() {
        d.note = Some("a folder (another checkout?)".into());
        return d;
    }
    if meta.len() > MAX_FILE {
        d.note = Some("too big to show".into());
        return d;
    }
    let Ok(bytes) = fs::read(&p) else {
        d.note = Some("can't read it".into());
        return d;
    };
    if bytes[..bytes.len().min(8192)].contains(&0) {
        d.note = Some("binary file".into());
        return d;
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<Line> = text
        .lines()
        .take(MAX_LINES)
        .enumerate()
        .map(|(i, l)| Line { kind: LineKind::Add, old: None, new: Some(i as u32 + 1), text: l.to_string() })
        .collect();
    d.added = lines.len();
    if lines.is_empty() {
        d.note = Some("empty file".into());
    } else {
        d.hunks.push(lines);
    }
    d
}

/// Unified diff text (one file) → hunks and counts.
fn parse_diff(out: &str, d: &mut FileDiff) {
    let (mut old, mut new) = (0u32, 0u32);
    let mut lines = 0usize;
    for l in out.lines() {
        if let Some(h) = l.strip_prefix("@@ ") {
            // @@ -a,b +c,d @@
            let mut it = h.split(' ');
            let num = |s: Option<&str>| -> u32 { s.and_then(|s| s[1..].split(',').next()?.parse().ok()).unwrap_or(1) };
            old = num(it.next());
            new = num(it.next());
            d.hunks.push(Vec::new());
            continue;
        }
        if l.starts_with("Binary files ") {
            d.note = Some("binary file".into());
            continue;
        }
        let Some(h) = d.hunks.last_mut() else { continue };
        if lines >= MAX_LINES {
            d.note = Some("too long to show whole".into());
            break;
        }
        let (kind, text) = match l.as_bytes().first() {
            Some(b'+') => (LineKind::Add, &l[1..]),
            Some(b'-') => (LineKind::Del, &l[1..]),
            Some(b' ') => (LineKind::Context, &l[1..]),
            None => (LineKind::Context, ""),
            _ => continue, // "\ No newline at end of file"
        };
        let line = match kind {
            LineKind::Add => {
                d.added += 1;
                new += 1;
                Line { kind, old: None, new: Some(new - 1), text: text.to_string() }
            }
            LineKind::Del => {
                d.removed += 1;
                old += 1;
                Line { kind, old: Some(old - 1), new: None, text: text.to_string() }
            }
            LineKind::Context => {
                old += 1;
                new += 1;
                Line { kind, old: Some(old - 1), new: Some(new - 1), text: text.to_string() }
            }
        };
        h.push(line);
        lines += 1;
    }
    if d.hunks.is_empty() && d.note.is_none() {
        d.note = Some(if d.entry.kind == Kind::Renamed { "renamed, no changes" } else { "no changes to show" }.into());
    }
}

// ---- changing things ----

/// Paths of `entries` as git arguments (a rename's old path too, so the deletion goes with it).
fn args_of(entries: &[Entry]) -> Vec<String> {
    entries.iter().flat_map(|e| e.from.iter().cloned().chain(std::iter::once(e.path.clone()))).collect()
}

fn run_paths(top: &Path, head: &[&str], paths: &[String]) -> Result<(), String> {
    let mut args: Vec<&str> = head.to_vec();
    args.push("--");
    args.extend(paths.iter().map(String::as_str));
    run(top, &args).map(|_| ())
}

/// `git add` these files, deletions included.
pub fn stage(top: &Path, entries: &[Entry]) -> Result<(), String> {
    run_paths(top, &["add", "-A"], &args_of(entries))
}

/// Take these files out of the index, keeping the files as they are.
pub fn unstage(top: &Path, entries: &[Entry]) -> Result<(), String> {
    if run(top, &["rev-parse", "--verify", "-q", "HEAD"]).is_ok() {
        run_paths(top, &["reset", "-q", "HEAD"], &args_of(entries))
    } else {
        run_paths(top, &["rm", "-q", "-r", "--cached", "--ignore-unmatch"], &args_of(entries))
    }
}

/// Commit what's staged with `msg`; with nothing staged, every tracked change (Zed's "Commit Tracked").
pub fn commit(top: &Path, msg: &str, tracked: bool) -> Result<String, String> {
    let mut c = git(top);
    c.args(["commit", "-q", "-F", "-"]);
    if tracked {
        c.arg("-a");
    }
    let mut child =
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    if let Some(mut i) = child.stdin.take() {
        let _ = i.write_all(msg.as_bytes());
    }
    let o = child.wait_with_output().map_err(|e| e.to_string())?;
    if !o.status.success() {
        let e = String::from_utf8_lossy(&o.stderr);
        let out = String::from_utf8_lossy(&o.stdout);
        let all = format!("{e}\n{out}");
        return Err(all.trim().lines().last().unwrap_or("commit failed").to_string());
    }
    let sha = run(top, &["rev-parse", "--short", "HEAD"]).unwrap_or_default();
    Ok(sha.trim().to_string())
}

/// Throw away the changes to `e`: back to HEAD, or to the trash when HEAD doesn't have it.
pub fn discard(top: &Path, e: &Entry) -> Result<(), String> {
    let in_head = |p: &str| run(top, &["cat-file", "-e", &format!("HEAD:{p}")]).is_ok();
    if e.kind == Kind::Untracked {
        return crate::platform::trash(&top.join(&e.path));
    }
    if let Some(f) = &e.from {
        // A rename: the new name goes, the old one comes back.
        unstage(top, std::slice::from_ref(e))?;
        if in_head(f) {
            run_paths(top, &["checkout", "HEAD"], std::slice::from_ref(f))?;
        }
        return crate::platform::trash(&top.join(&e.path));
    }
    if in_head(&e.path) {
        run_paths(top, &["checkout", "HEAD"], std::slice::from_ref(&e.path))
    } else {
        unstage(top, std::slice::from_ref(e))?;
        let p = top.join(&e.path);
        if p.exists() {
            crate::platform::trash(&p)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_status() {
        let out = "## main...origin/main [ahead 2, behind 1]\0 M src/a.rs\0MM b.txt\0A  new.rs\0R  to.rs\0from.rs\0?? x/y.txt\0UU c.rs\0 D gone.rs\0";
        let ch = parse_status(out);
        assert_eq!((ch.branch.as_str(), ch.ahead, ch.behind), ("main", 2, 1));
        let got: Vec<(&str, Kind, Staged)> = ch.entries.iter().map(|e| (e.path.as_str(), e.kind, e.staged)).collect();
        assert_eq!(
            got,
            vec![
                ("c.rs", Kind::Conflict, Staged::No),
                ("b.txt", Kind::Modified, Staged::Partly),
                ("gone.rs", Kind::Deleted, Staged::No),
                ("new.rs", Kind::Added, Staged::Yes),
                ("src/a.rs", Kind::Modified, Staged::No),
                ("to.rs", Kind::Renamed, Staged::Yes),
                ("x/y.txt", Kind::Untracked, Staged::No),
            ]
        );
        assert_eq!(ch.entry("to.rs").unwrap().from.as_deref(), Some("from.rs"));
        assert_eq!(parse_status("## No commits yet on main\0").branch, "main");
        assert_eq!(parse_status("## HEAD (no branch)\0").branch, "detached");
        assert_eq!(parse_status("## feat\0").branch, "feat");
    }

    #[test]
    fn parses_diff() {
        let e = Entry { path: "a".into(), from: None, kind: Kind::Modified, staged: Staged::No };
        let mut d = FileDiff { entry: e, hunks: vec![], added: 0, removed: 0, note: None };
        let out = "diff --git a/a b/a\nindex 1..2 100644\n--- a/a\n+++ b/a\n@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three\n@@ -10,2 +10,3 @@ fn x\n ten\n+new\n eleven\n\\ No newline at end of file\n";
        parse_diff(out, &mut d);
        assert_eq!((d.hunks.len(), d.added, d.removed), (2, 2, 1));
        let h = &d.hunks[0];
        assert_eq!((h[1].kind, h[1].old, h[1].new), (LineKind::Del, Some(2), None));
        assert_eq!((h[2].kind, h[2].old, h[2].new), (LineKind::Add, None, Some(2)));
        assert_eq!((h[3].old, h[3].new), (Some(3), Some(3)));
        let h = &d.hunks[1];
        assert_eq!(h.len(), 3);
        assert_eq!((h[1].kind, h[1].new, h[2].new), (LineKind::Add, Some(11), Some(12)));
    }

    fn sh(dir: &Path, args: &[&str]) {
        let ok = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap().status.success();
        assert!(ok, "git {args:?}");
    }

    /// Real git: list, diff, stage, unstage, commit and discard.
    #[test]
    fn stages_commits_and_discards() {
        let tmp = std::env::temp_dir().join(format!("pmux-changes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("d")).unwrap();
        let tmp = fs::canonicalize(&tmp).unwrap();
        sh(&tmp, &["init", "-q", "-b", "main"]);
        sh(&tmp, &["config", "user.name", "t"]);
        sh(&tmp, &["config", "user.email", "t@t"]);
        fs::write(tmp.join("d/new.txt"), "a\nb\n").unwrap();
        let ch = changes(&tmp.join("d")).unwrap();
        assert_eq!(ch.top, tmp);
        assert_eq!(ch.entries.len(), 1);
        assert_eq!(ch.entries[0].kind, Kind::Untracked);
        let d = diffs(&tmp, &ch.entries);
        assert_eq!(d[0].added, 2);
        // No commits yet: stage, unstage, stage, commit.
        stage(&tmp, &ch.entries).unwrap();
        let ch = changes(&tmp).unwrap();
        assert_eq!((ch.entries[0].kind, ch.entries[0].staged), (Kind::Added, Staged::Yes));
        assert_eq!(diffs(&tmp, &ch.entries)[0].added, 2);
        unstage(&tmp, &ch.entries).unwrap();
        assert_eq!(changes(&tmp).unwrap().entries[0].kind, Kind::Untracked);
        stage(&tmp, &changes(&tmp).unwrap().entries).unwrap();
        commit(&tmp, "first", false).unwrap();
        assert!(changes(&tmp).unwrap().entries.is_empty());
        // A change to a tracked file: its diff, then Commit Tracked with nothing staged.
        fs::write(tmp.join("d/new.txt"), "a\nB\n").unwrap();
        let ch = changes(&tmp).unwrap();
        let d = diffs(&tmp, &ch.entries);
        assert_eq!((d[0].added, d[0].removed), (1, 1));
        commit(&tmp, "second", true).unwrap();
        assert!(changes(&tmp).unwrap().entries.is_empty());
        assert!(commit(&tmp, "empty", false).is_err());
        // Discard brings back HEAD's version.
        fs::write(tmp.join("d/new.txt"), "changed\n").unwrap();
        discard(&tmp, &changes(&tmp).unwrap().entries[0]).unwrap();
        assert_eq!(fs::read_to_string(tmp.join("d/new.txt")).unwrap(), "a\nB\n");
        let _ = fs::remove_dir_all(&tmp);
    }
}
