//! Unix-socket API: one JSON request per connection, one JSON reply.
use crate::app::{Ev, Tx};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

/// Printed by `pmux guide`: how an agent running in a pane should use pmux.
pub const GUIDE: &str = "pmux guide (for agents)

You are running inside pmux if $PMUX=1. Your pane is $PMUX_PANE.
Your project is $PMUX_PROJECT, worktree $PMUX_WORKTREE, workspace $PMUX_WORKSPACE.

Orient (only when the task involves other panes):
  pmux tree                 see the folder tree, worktrees and panes; yours is marked ◀ here
  pmux ls                   one line per pane: id, agent, state, location, title

Identity:
  pmux title \"Review auth\"  2-4 words, role first, distinct from siblings
  pmux agent cwd <dir>     report the folder my session works in, so my tab follows it

Coordinate:
  pmux read %2 40           last 40 lines of pane %2
  pmux send %2 \"text\"       type text + Enter into pane %2 (a poke, not durable)
  pmux wait %2              block until %2 stops working; prints idle|waiting|done|error
  pmux wait %2 --match RE --timeout 60   block until a line of its screen matches
  pmux new claude           open a pane next to you and run a command in it
  pmux open src/x.rs        show a file to the operator in an editor tab (no focus change)

Job runs (when a pmux job started you): hand over what you made, shown with the run
  pmux result ~/briefs/x.html   a file (a page opens in the browser) or a URL; may repeat
  pmux result --text \"...\"      or the result itself, as text

State (the sidebar shows it to the operator):
  pmux status working|waiting|idle|done|error|clear
";

#[derive(Serialize, Deserialize)]
pub struct Request {
    pub caller: Option<String>,
    pub args: Vec<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Reply {
    pub ok: bool,
    pub out: String,
}

impl Reply {
    pub fn ok(out: impl Into<String>) -> Self {
        Reply { ok: true, out: out.into() }
    }
    pub fn err(out: impl Into<String>) -> Self {
        Reply { ok: false, out: out.into() }
    }
}

/// Sockets live here. `PMUX_RUNTIME_DIR` moves them (a separate pmux, e.g. for testing).
pub fn sock_dir() -> PathBuf {
    std::env::var_os("PMUX_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/tmp/pmux-{}", unsafe { libc::getuid() })))
}

/// [`sock_dir`], created private to this user if it's missing. `/tmp` is shared, so a directory
/// someone else made there (or a link they planted) would let them reach the sockets or redirect
/// `hold.log`: refuse one that isn't a real directory owned by this user, and close one that
/// others can enter.
pub fn ensure_sock_dir() -> std::io::Result<PathBuf> {
    let dir = sock_dir();
    ensure_private_dir(&dir)?;
    Ok(dir)
}

fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let m = std::fs::symlink_metadata(dir)?;
    if !m.is_dir() || m.uid() != unsafe { libc::getuid() } {
        let msg = format!("{} isn't a directory of yours: remove it and try again", dir.display());
        return Err(Error::new(ErrorKind::PermissionDenied, msg));
    }
    if m.mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Bind the window's API socket and serve it on a thread: each request goes to the event loop as
/// `Ev::Api`, which sends the reply back. Fails if another window already has it.
pub fn listen(tx: Tx) -> std::io::Result<PathBuf> {
    let dir = ensure_sock_dir()?;
    // One window, at a fixed path: terminals outlive the window, so their $PMUX_SOCKET must
    // still reach the next one.
    let path = dir.join("pmux.sock");
    if UnixStream::connect(&path).is_ok() {
        return Err(std::io::Error::new(std::io::ErrorKind::AddrInUse, "pmux is already open"));
    }
    serve_at(&path, move |req, rtx| tx.send_event(Ev::Api(req, rtx)).is_ok())?;
    Ok(path)
}

/// Where the background pmux answers commands while no window is open.
pub fn hold_sock() -> PathBuf {
    sock_dir().join("hold-api.sock")
}

/// Answer requests on `path`: `on` gets each one with a channel for its reply (false: shutting down).
pub fn serve_at(
    path: &std::path::Path,
    on: impl Fn(Request, std::sync::mpsc::Sender<Reply>) -> bool + Send + Clone + 'static,
) -> std::io::Result<()> {
    let _ = std::fs::remove_file(path);
    let l = UnixListener::bind(path)?;
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let on = on.clone();
            std::thread::spawn(move || serve(&s, on));
        }
    });
    Ok(())
}

fn serve(s: &UnixStream, on: impl Fn(Request, std::sync::mpsc::Sender<Reply>) -> bool) {
    let mut line = String::new();
    let mut r = BufReader::new(s);
    if r.read_line(&mut line).is_err() {
        return;
    }
    let reply = match serde_json::from_str::<Request>(&line) {
        Ok(req) => {
            let (rtx, rrx) = channel();
            if !on(req, rtx) {
                return;
            }
            rrx.recv().unwrap_or_else(|_| Reply::err("pmux closed"))
        }
        Err(e) => Reply::err(format!("bad request: {e}")),
    };
    let mut w = s;
    let _ = w.write_all(crate::util::json_str(&reply).as_bytes());
}

fn connect() -> Option<UnixStream> {
    let p = std::env::var("PMUX_SOCKET").map(PathBuf::from).unwrap_or_else(|_| sock_dir().join("pmux.sock"));
    // No window open: the background pmux answers what it can.
    UnixStream::connect(p).or_else(|_| UnixStream::connect(hold_sock())).ok()
}

/// `pmux wait`'s `--timeout` value: seconds, fractions allowed. None for anything that isn't a
/// non-negative number a `Duration` holds (`-1`, `nan`, `inf`, `1e30`).
pub fn parse_secs(s: &str) -> Option<Duration> {
    s.parse::<f64>().ok().and_then(|t| Duration::try_from_secs_f64(t).ok())
}

/// Where `pmux wait`'s `--timeout` seconds are in `args` (the last one, as the window reads them)
/// and when they run out. The client keeps that deadline, so a wait that outlives a window
/// relaunch still ends on time.
fn wait_deadline(args: &[String]) -> Option<(usize, Instant)> {
    let mut found = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--match" => i += 1,
            "--timeout" => {
                found = Some(i + 1);
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }
    let at = found?;
    let t = parse_secs(args.get(at)?)?;
    Some((at, Instant::now().checked_add(t)?))
}

/// `pmux <cmd>`: send one request to the running window and print the reply. Returns the exit code.
pub fn client(mut args: Vec<String>) -> i32 {
    // `open` takes a path relative to the caller's cwd; the app has its own cwd. So does `result`,
    // unless it's text or a URL.
    let path_arg = match args.first().map(String::as_str) {
        Some("open") => true,
        Some("result") => args.get(1).is_some_and(|a| a != "--text" && !a.contains("://")),
        _ => false,
    };
    if path_arg {
        if let Some(p) = args.get_mut(1) {
            if let Ok(abs) = std::fs::canonicalize(&*p) {
                *p = abs.display().to_string();
            }
        }
    }
    let wait = args.first().map(String::as_str) == Some("wait");
    let deadline = if wait { wait_deadline(&args) } else { None };
    let mut req = Request { caller: std::env::var("PMUX_PANE").ok(), args };
    let reply = loop {
        // Each window it goes to gets only the time that's left.
        if let Some((at, end)) = deadline {
            req.args[at] = format!("{:.3}", end.saturating_duration_since(Instant::now()).as_secs_f64());
        }
        let mut msg = crate::util::json_str(&req);
        msg.push('\n');
        let Some(mut s) = connect() else {
            eprintln!("pmux: no pmux window open (open one with `pmux`)");
            return 1;
        };
        if s.write_all(msg.as_bytes()).is_err() {
            return 1;
        }
        let mut buf = String::new();
        let _ = s.read_to_string(&mut buf);
        let r = serde_json::from_str::<Reply>(&buf);
        // The window closed (or is being relaunched) during a `wait`: wait for the next one.
        let gone = |r: &Reply| !r.ok && (r.out == "pmux closed" || r.out.contains("needs the pmux window open"));
        if wait && r.as_ref().map_or(true, gone) {
            let left = deadline.map(|(_, end)| end.saturating_duration_since(Instant::now()));
            if left == Some(Duration::ZERO) {
                break Ok(Reply::err("timed out"));
            }
            std::thread::sleep(left.map_or(Duration::from_secs(1), |l| l.min(Duration::from_secs(1))));
            continue;
        }
        break r;
    };
    match reply {
        Ok(r) if r.ok => {
            print!("{}", r.out);
            if !r.out.is_empty() && !r.out.ends_with('\n') {
                println!();
            }
            0
        }
        Ok(r) => {
            eprintln!("pmux: {}", r.out);
            1
        }
        Err(_) => {
            eprintln!("pmux: bad reply");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ensure_private_dir, parse_secs, wait_deadline};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::time::{Duration, Instant};

    #[test]
    fn timeout_seconds_never_panic() {
        assert_eq!(parse_secs("1.5"), Some(Duration::from_millis(1500)));
        assert_eq!(parse_secs("0"), Some(Duration::ZERO));
        for bad in ["-1", "nan", "inf", "1e30", "x", ""] {
            assert_eq!(parse_secs(bad), None, "{bad}");
        }
    }

    #[test]
    fn wait_deadline_finds_the_last_timeout() {
        let args = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        assert!(wait_deadline(&args("wait %2")).is_none());
        // `--timeout` as --match's pattern is a pattern, not a flag.
        assert!(wait_deadline(&args("wait %2 --match --timeout")).is_none());
        let (at, end) = wait_deadline(&args("wait %2 --timeout 99 idle --timeout 5")).unwrap();
        assert_eq!(at, 6);
        assert!(end <= Instant::now() + Duration::from_secs(5));
        // Huge (maybe past what an Instant holds): no panic.
        let _ = wait_deadline(&args("wait %2 --timeout 1e18"));
    }

    #[test]
    fn sock_dir_is_made_private_and_links_are_refused() {
        let base = std::env::temp_dir().join(format!("pmux-sockdir-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let mode = |p: &std::path::Path| std::fs::symlink_metadata(p).unwrap().mode() & 0o777;

        // Missing (parents too): created 0700.
        let dir = base.join("a/run");
        ensure_private_dir(&dir).unwrap();
        assert_eq!(mode(&dir), 0o700);

        // Ours but open to others: closed.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        ensure_private_dir(&dir).unwrap();
        assert_eq!(mode(&dir), 0o700);

        // A link (as someone could plant in /tmp): refused, even to a directory of ours.
        let link = base.join("link");
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        assert!(ensure_private_dir(&link).is_err());

        // A file in the way: refused.
        let file = base.join("file");
        std::fs::write(&file, b"").unwrap();
        assert!(ensure_private_dir(&file).is_err());

        std::fs::remove_dir_all(&base).unwrap();
    }
}
