//! Ending every process a closed tab started. `SIGHUP` to the terminal's process groups ends the
//! shell and its jobs, but not what left them: an agent's background commands run in sessions of
//! their own (Claude Code's `run_in_background`, `nohup`, `setsid`, daemons) and outlive the agent
//! under launchd. They still carry the tab's environment, so they are found by its `PMUX_TAB`
//! (or, for shells started before it existed, `PMUX_PANE`).
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// A process: its parent and when it started (to tell a reused pid apart).
#[derive(Clone, Copy, Debug)]
struct Proc {
    ppid: i32,
    start: u64,
}

/// How long the processes get to exit after `SIGHUP`, then after `SIGTERM`, before `SIGKILL`.
const AFTER_HUP: Duration = Duration::from_millis(1500);
const AFTER_TERM: Duration = Duration::from_secs(3);

/// The environment entry that marks the processes of one tab.
pub(super) fn tab_var(token: &str) -> String {
    format!("PMUX_TAB={token}")
}

/// End every process of the tab whose shell is `shell` (`None` once it has exited) and whose
/// processes carry `var` (`PMUX_TAB=…`) in their environment, on a thread: the shell's descendants
/// as they are now, and every process with `var`. Signals go `SIGHUP`, `SIGTERM`, `SIGKILL`, with
/// time to exit in between; whatever is gone by then is left alone.
pub(super) fn reap(shell: Option<i32>, var: String) {
    let procs = all();
    // Before the shell's children are orphaned: they may have dropped the variable.
    let tree: HashMap<i32, Proc> = match shell {
        Some(s) => {
            let mut t = descendants(&procs, &[s]);
            t.retain(|p| *p != s);
            t.into_iter().filter_map(|p| procs.get(&p).map(|i| (p, *i))).collect()
        }
        None => HashMap::new(),
    };
    std::thread::spawn(move || {
        for (sig, wait) in [(libc::SIGHUP, Duration::ZERO), (libc::SIGTERM, AFTER_HUP), (libc::SIGKILL, AFTER_TERM)] {
            std::thread::sleep(wait);
            let procs = all();
            let mut targets = find(&procs, var.as_bytes());
            // The shell's tree as it was, minus pids that ended and were reused since.
            targets
                .extend(tree.iter().filter(|(p, i)| procs.get(p).is_some_and(|n| n.start == i.start)).map(|(p, _)| *p));
            let mut targets = descendants(&procs, &targets.into_iter().collect::<Vec<_>>());
            // An app opened from the tab, and its helpers, stay.
            let apps: Vec<i32> = targets.iter().copied().filter(|p| is_app(*p)).collect();
            for p in descendants(&procs, &apps) {
                targets.remove(&p);
            }
            for p in protect(&procs, targets) {
                unsafe { libc::kill(p, sig) };
            }
        }
    });
}

/// Processes with `var` in their environment, plus the orphaned parents that started them (a
/// parent may have overwritten its environment with a new process title, as `npm exec` does).
/// Apps (`….app/Contents/…`) are left alone: an editor opened from the tab outlives it.
fn find(procs: &HashMap<i32, Proc>, var: &[u8]) -> HashSet<i32> {
    let mine = ancestors(procs);
    let mut buf = Vec::new();
    let found: Vec<i32> =
        procs.keys().copied().filter(|p| !mine.contains(p) && env_has(*p, var, &mut buf) && !is_app(*p)).collect();
    let mut out: HashSet<i32> = found.iter().copied().collect();
    for p in found {
        // Climb to launchd; a chain through the holder or the window belongs to a live tab.
        let mut chain = vec![];
        let mut cur = p;
        while let Some(i) = procs.get(&cur) {
            if i.ppid <= 1 {
                out.extend(chain);
                break;
            }
            if mine.contains(&i.ppid) || out.contains(&i.ppid) || is_app(i.ppid) {
                break;
            }
            chain.push(i.ppid);
            cur = i.ppid;
        }
    }
    out
}

fn is_app(pid: i32) -> bool {
    crate::pty::proc_path(pid).is_some_and(|p| p.contains(".app/Contents/"))
}

/// This process and its ancestors (the holder and the window that started it).
fn ancestors(procs: &HashMap<i32, Proc>) -> HashSet<i32> {
    let mut out = HashSet::new();
    let mut p = std::process::id() as i32;
    while out.insert(p) {
        match procs.get(&p) {
            Some(i) if i.ppid > 1 => p = i.ppid,
            _ => break,
        }
    }
    out
}

/// `roots` and all their descendants.
fn descendants(procs: &HashMap<i32, Proc>, roots: &[i32]) -> HashSet<i32> {
    let mut kids: HashMap<i32, Vec<i32>> = HashMap::new();
    for (p, i) in procs {
        kids.entry(i.ppid).or_default().push(*p);
    }
    let mut out: HashSet<i32> = HashSet::new();
    let mut todo: Vec<i32> = roots.to_vec();
    while let Some(p) = todo.pop() {
        if out.insert(p) {
            todo.extend(kids.get(&p).into_iter().flatten());
        }
    }
    out
}

/// Drop launchd, this process and its ancestors.
fn protect(procs: &HashMap<i32, Proc>, mut targets: HashSet<i32>) -> HashSet<i32> {
    let mine = ancestors(procs);
    targets.retain(|p| *p > 1 && !mine.contains(p));
    targets
}

/// This user's processes.
#[cfg(target_os = "macos")]
fn all() -> HashMap<i32, Proc> {
    let n = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if n <= 0 {
        return HashMap::new();
    }
    let mut pids = vec![0i32; n as usize + 64];
    let n = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), (pids.len() * 4) as i32) };
    pids.truncate(n.max(0) as usize);
    let uid = unsafe { libc::getuid() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    pids.into_iter()
        .filter_map(|pid| {
            let mut i: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
            let r = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut i).cast(), size) };
            (r == size && i.pbi_uid == uid).then_some((pid, Proc { ppid: i.pbi_ppid as i32, start: i.pbi_start_tvsec }))
        })
        .collect()
}

#[cfg(not(target_os = "macos"))]
fn all() -> HashMap<i32, Proc> {
    use std::os::unix::fs::MetadataExt;
    let uid = unsafe { libc::getuid() };
    let Ok(dir) = std::fs::read_dir("/proc") else { return HashMap::new() };
    dir.flatten()
        .filter_map(|e| {
            let pid: i32 = e.file_name().to_str()?.parse().ok()?;
            if e.metadata().ok()?.uid() != uid {
                return None;
            }
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            // Fields after the command, which is in parentheses and may hold spaces.
            let f: Vec<&str> = stat[stat.rfind(')')? + 2..].split(' ').collect();
            Some((pid, Proc { ppid: f.get(1)?.parse().ok()?, start: f.get(19)?.parse().ok()? }))
        })
        .collect()
}

/// Whether `pid`'s environment holds the entry `var` (`NAME=value`). `buf` is reused across calls.
#[cfg(target_os = "macos")]
fn env_has(pid: i32, var: &[u8], buf: &mut Vec<u8>) -> bool {
    if buf.is_empty() {
        let mut max: libc::c_int = 0;
        let mut len = std::mem::size_of::<libc::c_int>();
        let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
        let ok =
            unsafe { libc::sysctl(mib.as_mut_ptr(), 2, (&raw mut max).cast(), &raw mut len, std::ptr::null_mut(), 0) };
        buf.resize(if ok == 0 && max > 0 { max as usize } else { 1 << 20 }, 0);
    }
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut len = buf.len();
    if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &raw mut len, std::ptr::null_mut(), 0) } != 0
        || len < 4
    {
        return false;
    }
    // argc, the executable path, padding NULs, argv, then the environment.
    let argc = i32::from_ne_bytes(buf[..4].try_into().unwrap()) as usize;
    let mut parts = buf[4..len].split(|b| *b == 0).filter(|s| !s.is_empty()).skip(1 + argc);
    parts.any(|s| s == var)
}

#[cfg(not(target_os = "macos"))]
fn env_has(pid: i32, var: &[u8], _: &mut Vec<u8>) -> bool {
    std::fs::read(format!("/proc/{pid}/environ")).is_ok_and(|b| b.split(|c| *c == 0).any(|s| s == var))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    #[test]
    fn sees_own_env() {
        let me = std::process::id() as i32;
        let mut buf = vec![];
        let (k, v) = std::env::vars().next().unwrap();
        assert!(env_has(me, format!("{k}={v}").as_bytes(), &mut buf));
        assert!(!env_has(me, b"PMUX_TAB=nope-not-set", &mut buf));
    }

    #[test]
    fn spares_the_holder() {
        let procs = all();
        let me = std::process::id() as i32;
        let parent = procs[&me].ppid;
        let left = protect(&procs, [me, parent, 1].into_iter().collect());
        assert!(left.is_empty());
    }

    /// Run by `ends_detached_processes`: a process in a session of its own that ignores the
    /// hangup and `SIGTERM`, as a stubborn background command would.
    #[test]
    #[ignore]
    fn stubborn_sleeper() {
        if std::env::var_os("PMUX_TAB").is_none() {
            return;
        }
        unsafe {
            libc::setsid();
            libc::signal(libc::SIGHUP, libc::SIG_IGN);
            libc::signal(libc::SIGTERM, libc::SIG_IGN);
        }
        std::thread::sleep(Duration::from_secs(60));
    }

    /// A process that left the tab's session is found by its variable and ended. (System binaries
    /// hide their environment, so the test runs itself.)
    #[test]
    fn ends_detached_processes() {
        let token = format!("test.{}.{}", std::process::id(), all().len());
        let var = tab_var(&token);
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "hold::reap::tests::stubborn_sleeper"])
            .env("PMUX_TAB", &token)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id() as i32;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !find(&all(), var.as_bytes()).contains(&pid) {
            assert!(std::time::Instant::now() < deadline, "{pid} not found by {var}");
            std::thread::sleep(Duration::from_millis(50));
        }
        reap(None, var);
        let deadline = std::time::Instant::now() + AFTER_HUP + AFTER_TERM + Duration::from_secs(3);
        loop {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "{pid} survived");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}
