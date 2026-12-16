//! The holder side: accept windows, read terminals, answer their queries, detect agents.
use super::*;

/// A pipe for stopping readers, both ends close-on-exec, the read end non-blocking (to drain it).
fn stop_pipe() -> io::Result<(RawFd, RawFd)> {
    let mut fds = [0; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    unsafe {
        for fd in fds {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        libc::fcntl(fds[0], libc::F_SETFL, libc::O_NONBLOCK);
    }
    Ok((fds[0], fds[1]))
}

/// Read a terminal's output on a thread until it ends (`Exit`, reaping the shell if it's
/// `ours`) or `stop` becomes readable (`Stopped`, leaving unread output in the PTY for whoever
/// reads it next).
pub(super) fn read_term(id: u32, mut r: File, shell: Option<i32>, stop: RawFd, tx: Sender<In>) {
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut fds = [
                libc::pollfd { fd: r.as_raw_fd(), events: libc::POLLIN, revents: 0 },
                libc::pollfd { fd: stop, events: libc::POLLIN, revents: 0 },
            ];
            if unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) } < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            if fds[1].revents != 0 {
                let _ = tx.send(In::Stopped(id));
                return;
            }
            if fds[0].revents == 0 {
                continue;
            }
            match r.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if tx.send(In::Output(id, buf[..n].to_vec())).is_err() {
                        return;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        if let Some(pid) = shell {
            let mut st = 0;
            unsafe { libc::waitpid(pid, &raw mut st, 0) };
        }
        let _ = tx.send(In::Exit(id));
    });
}

/// `pmux hold`: run until the last terminal ends with no window attached. With `--takeover`, take
/// the running holder's terminals first (saying `ok` on stdout once serving them).
pub fn run(args: &[String]) -> i32 {
    let path = sock_path();
    let takeover = args.iter().any(|a| a == "--takeover");
    // Colour queries are answered here while no window is open: use the user's theme.
    if let Ok(s) = crate::settings::load() {
        if let Ok(t) = crate::theme::load(&s.theme, &s.colors) {
            crate::theme::set(t);
        }
    }
    let mut taken = None;
    if let Ok(s) = UnixStream::connect(&path) {
        if !takeover {
            eprintln!("pmux hold: already running");
            return 1;
        }
        match receive(s) {
            Ok(t) => taken = Some(t),
            Err(e) => {
                eprintln!("pmux hold: takeover: {e}");
                return 1;
            }
        }
    }
    if let Err(e) = crate::api::ensure_sock_dir() {
        eprintln!("pmux hold: {e}");
        return 1;
    }
    let (tx, rx) = channel();
    let stop = match stop_pipe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("pmux hold: {e}");
            return 1;
        }
    };
    let mut h = Holder {
        terms: BTreeMap::new(),
        win: None,
        layout: String::new(),
        tx: tx.clone(),
        next_id: 1,
        due: None,
        stop,
        handoff: None,
        handed: false,
        unseen: vec![],
    };
    // Taking over: serve the terminals before the old holder's sockets are replaced.
    let adopted = taken.is_some();
    if let Some(t) = taken {
        if let Err(e) = h.adopt(t) {
            eprintln!("pmux hold: takeover: {e}");
            return 1;
        }
    }
    let _ = std::fs::remove_file(&path);
    let l = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("pmux hold: {e}");
            return 1;
        }
    };
    let atx = tx.clone();
    std::thread::spawn(move || {
        for (gen, s) in (1u64..).zip(l.incoming().flatten()) {
            if atx.send(In::Attach(gen, s)).is_err() {
                return;
            }
        }
    });
    let atx = tx.clone();
    if let Err(e) = crate::api::serve_at(&crate::api::hold_sock(), move |req, rtx| atx.send(In::Api(req, rtx)).is_ok())
    {
        eprintln!("pmux hold: {e}");
    }
    drop(tx);
    if !adopted {
        h.restore();
    }
    if takeover {
        // Tell the window it can attach, then let go of its pipe.
        println!("ok");
        if let Ok(null) = File::options().write(true).open("/dev/null") {
            unsafe { libc::dup2(null.as_raw_fd(), 1) };
        }
    }
    loop {
        let ev = match h.due {
            Some(d) => match rx.recv_timeout(d.saturating_duration_since(Instant::now())) {
                Ok(ev) => Some(ev),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
                Err(_) => break,
            },
            None => match rx.recv() {
                Ok(ev) => Some(ev),
                Err(_) => break,
            },
        };
        match ev {
            Some(ev) => {
                if h.handle(ev) {
                    break;
                }
            }
            None => h.detect_due(),
        }
    }
    if h.handed {
        eprintln!("pmux hold: handed {} terminals over", h.terms.len());
    } else {
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(crate::api::hold_sock());
    }
    0
}

impl Holder {
    fn send(&mut self, tag: u8, id: u32, p: &[u8]) {
        if let Some((_, s)) = &mut self.win {
            if write_frame(s, tag, id, p).is_err() {
                self.win = None;
            }
        }
    }

    /// Handle one event; true when it's time to exit.
    fn handle(&mut self, ev: In) -> bool {
        match ev {
            In::Attach(gen, s) => self.attach(gen, s),
            In::Detach(gen) => {
                if self.handoff.as_ref().is_some_and(|h| h.gen == gen) {
                    self.abort_handoff();
                }
                if self.win.as_ref().is_some_and(|(g, _)| *g == gen) {
                    self.win = None;
                    self.save();
                }
            }
            In::Frame(gen, tag, id, p) => {
                if self.win.as_ref().is_some_and(|(g, _)| *g == gen) {
                    match tag {
                        HANDOFF if self.handoff.is_none() => self.begin_handoff(gen),
                        TAKEN if self.handoff.as_ref().is_some_and(|h| h.sent) => {
                            self.handed = true;
                            return true;
                        }
                        _ => self.frame(tag, id, &p),
                    }
                }
            }
            In::Output(id, data) => self.output(id, &data),
            In::Exit(id) => {
                if let Some(t) = self.terms.remove(&id) {
                    // What it started in the background goes with it.
                    reap::reap(None, t.tab_var());
                    self.send(EXIT, id, &[]);
                    self.save();
                }
                self.reader_done(id);
            }
            In::Stopped(id) => match self.handoff {
                Some(_) => self.reader_done(id),
                // It saw the stop just before an aborted handoff drained it.
                None => self.restart_reader(id),
            },
            In::Api(req, rtx) => {
                let r = self.api(&req);
                let _ = rtx.send(r);
            }
        }
        self.terms.is_empty() && self.win.is_none()
    }

    fn attach(&mut self, gen: u64, s: UnixStream) {
        let Ok(r) = s.try_clone() else { return };
        // A new window replaces the old one.
        if let Some((_, old)) = self.win.take() {
            let _ = old.shutdown(std::net::Shutdown::Both);
        }
        self.win = Some((gen, s));
        let w = Welcome {
            version: VERSION,
            layout: self.layout.clone(),
            terms: self.terms.values().map(|t| t.info.clone()).collect(),
            next_id: self.next_id,
            build: BUILD.to_string(),
        };
        self.unseen = self.terms.values().filter(|t| t.info.worked).map(|t| t.info.id).collect();
        for t in self.terms.values_mut() {
            t.info.worked = false;
        }
        self.send(WELCOME, 0, &crate::util::json(&w));
        let screens: Vec<(u32, Vec<u8>)> =
            self.terms.iter().map(|(id, t)| (*id, t.vt.dump(t.title.as_deref()))).collect();
        for (id, b) in screens {
            self.send(SCREEN, id, &b);
        }
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let mut r = r;
            while let Ok((tag, id, p)) = read_frame(&mut r) {
                if tx.send(In::Frame(gen, tag, id, p)).is_err() {
                    return;
                }
            }
            let _ = tx.send(In::Detach(gen));
        });
    }

    fn frame(&mut self, tag: u8, id: u32, p: &[u8]) {
        match tag {
            SPAWN => {
                match serde_json::from_slice::<Spawn>(p).map_err(|e| e.to_string()).and_then(|s| self.spawn(id, s)) {
                    Ok(()) => self.save(),
                    Err(e) => {
                        self.send(FAILED, id, e.as_bytes());
                        self.send(EXIT, id, &[]);
                    }
                }
            }
            INPUT => {
                if let Some(t) = self.terms.get_mut(&id) {
                    t.write(p);
                }
            }
            RESIZE if p.len() == 8 => {
                let v: Vec<u16> = p.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                if let Some(t) = self.terms.get_mut(&id) {
                    t.info.rows = v[0];
                    t.info.cols = v[1];
                    t.vt.resize(v[1] as usize, v[0] as usize);
                    pty::resize(&t.master, v[0], v[1], v[2], v[3]);
                }
            }
            KILL => {
                if let Some(t) = self.terms.get(&id) {
                    for pg in [t.pgid, t.shell] {
                        if pg > 1 {
                            unsafe { libc::kill(-pg, libc::SIGHUP) };
                        }
                    }
                    // Also what runs in sessions of its own, which the hangup doesn't reach.
                    reap::reap((t.shell > 1).then_some(t.shell), t.tab_var());
                }
            }
            LAYOUT => {
                self.layout = String::from_utf8_lossy(p).into_owned();
                self.save();
            }
            META => {
                if let (Some(t), Ok(m)) = (self.terms.get_mut(&id), serde_json::from_slice(p)) {
                    t.info.meta = m;
                    self.save();
                }
            }
            VIEW => {
                if let (Some(t), Ok(m)) = (self.terms.get_mut(&id), serde_json::from_slice::<Moved>(p)) {
                    t.info.view = m.view.clone();
                    t.spawn.view = m.view;
                    for (k, v) in m.env {
                        match t.spawn.env.iter_mut().find(|(n, _)| *n == k) {
                            Some(e) => e.1 = v,
                            None => t.spawn.env.push((k, v)),
                        }
                    }
                    self.save();
                }
            }
            _ => {}
        }
    }

    pub(super) fn spawn(&mut self, id: u32, mut s: Spawn) -> Result<(), String> {
        if self.terms.contains_key(&id) {
            return Err(format!("terminal {id} exists"));
        }
        self.next_id = self.next_id.max(id + 1);
        // Marks every process the tab starts, so closing it can find them (`reap`). Unique
        // across holders: pane ids repeat between instances.
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let token = format!("{id}.{nanos:x}.{}", std::process::id());
        match s.env.iter_mut().find(|(k, _)| k == TAB_VAR) {
            Some(e) => e.1 = token,
            None => s.env.push((TAB_VAR.to_string(), token)),
        }
        let env: Vec<(&str, String)> = s.env.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        let p = pty::spawn(&s.cwd, s.rows, s.cols, &env).map_err(|e| e.to_string())?;
        let r = p.master.try_clone().map_err(|e| e.to_string())?;
        let shell = p.child.id() as i32;
        read_term(id, r, Some(shell), self.stop.0, self.tx.clone());
        if let Some(h) = &mut self.handoff {
            h.pending.insert(id);
        }
        let info = TermInfo {
            id,
            view: s.view.clone(),
            rows: s.rows,
            cols: s.cols,
            agent: None,
            meta: Meta::default(),
            worked: false,
            screen: None,
            cwd: None,
        };
        let long_ago = Instant::now().checked_sub(Duration::from_secs(60)).unwrap();
        let vt = Vt::new(s.cols as usize, s.rows as usize);
        let t = Term {
            vt,
            master: p.master,
            shell,
            ours: true,
            pgid: shell,
            info,
            spawn: s,
            title: None,
            last_probe: long_ago,
            last_output: long_ago,
            argv: vec![],
            session: None,
            screen: None,
            last_detect: long_ago,
            detect_due: false,
            shell_cwd: None,
            hooked_cwd: false,
        };
        self.terms.insert(id, t);
        Ok(())
    }

    fn output(&mut self, id: u32, data: &[u8]) {
        let attached = self.win.is_some();
        let Some(t) = self.terms.get_mut(&id) else { return };
        t.last_output = Instant::now();
        if !attached && t.info.agent.is_some() {
            t.info.worked = true;
        }
        for e in t.vt.feed(data) {
            match e {
                TEvent::PtyWrite(s) => t.write(s.as_bytes()),
                TEvent::Title(s) => t.title = Some(s),
                TEvent::ResetTitle => t.title = None,
                // With a window attached it answers these (it knows colours and cell size).
                TEvent::ColorRequest(i, f) if !attached => {
                    let rgb = t.vt.term.colors()[i].unwrap_or_else(|| crate::ui::default_color(i));
                    t.write(f(rgb).as_bytes());
                }
                TEvent::TextAreaSizeRequest(f) if !attached => {
                    let ws =
                        WindowSize { num_lines: t.info.rows, num_cols: t.info.cols, cell_width: 0, cell_height: 0 };
                    t.write(f(ws).as_bytes());
                }
                _ => {}
            }
        }
        t.detect_due = true;
        let now = Instant::now();
        let next = t.last_detect + DETECT_EVERY;
        self.send(OUTPUT, id, data);
        if now - self.terms[&id].last_probe > PROBE_EVERY {
            self.probe(id);
        }
        if now >= next {
            self.detect(id);
        } else {
            self.due = Some(self.due.map_or(next, |d| d.min(next)));
        }
    }

    /// Which process owns the terminal: detects agents starting and exiting.
    fn probe(&mut self, id: u32) {
        let Some(t) = self.terms.get_mut(&id) else { return };
        let mut changed = None;
        t.last_probe = Instant::now();
        {
            // 0 / -1: no foreground job (the shell is exiting) or an error. Never adopt it:
            // `kill(-0, …)` would signal the holder's own process group.
            let pg = pty::fg_pgrp(&t.master);
            if pg > 0 && pg != t.pgid {
                t.pgid = pg;
                let a = pty::proc_path(pg).as_deref().and_then(pty::agent_of).map(String::from);
                if a != t.info.agent {
                    t.argv = if a.is_some() { pty::proc_args(pg) } else { vec![] };
                    t.info.agent.clone_from(&a);
                    t.info.meta.state = None;
                    t.info.worked = false;
                    // A new agent may have a hook of its own (`pmux agent cwd`).
                    t.hooked_cwd = false;
                    // The hook may report the session before the agent is seen here: keep it
                    // until the agent exits.
                    if a.is_none() {
                        t.session = None;
                    }
                    t.screen = None;
                    changed = Some(a);
                }
            }
        }
        if let Some(a) = changed {
            self.send(AGENT, id, a.as_deref().unwrap_or("").as_bytes());
            self.send(STATE, id, &[]);
            self.save();
        }
        // At the shell's prompt: a `cd` moves where the terminal works. Only a change counts, so
        // an agent exiting (its shell still where it started) doesn't move anything.
        let Some(t) = self.terms.get_mut(&id) else { return };
        let moved = if t.info.agent.is_some() {
            // An agent without a hook of its own (`pmux agent cwd`): follow its process, so an
            // agent that `cd`s into a worktree takes its tab along, whatever the agent.
            if t.hooked_cwd {
                None
            } else {
                pty::proc_cwd(t.pgid).filter(|c| t.info.cwd.as_deref() != Some(c.as_path()))
            }
        } else if t.pgid == t.shell {
            pty::proc_cwd(t.shell).filter(|cwd| t.shell_cwd.replace(cwd.clone()).is_some_and(|old| old != *cwd))
        } else {
            None
        };
        if let Some(cwd) = moved {
            self.set_cwd(id, &cwd);
        }
    }

    /// The terminal works in `dir` now: tell the window, which moves its tab to that worktree.
    pub(super) fn set_cwd(&mut self, id: u32, dir: &Path) {
        let Some(t) = self.terms.get_mut(&id) else { return };
        if t.info.cwd.as_deref() == Some(dir) {
            return;
        }
        t.info.cwd = Some(dir.to_path_buf());
        self.send(CWD, id, dir.as_os_str().as_encoded_bytes());
    }

    /// Look at the screens that changed since they were last looked at.
    fn detect_due(&mut self) {
        self.due = None;
        let ids: Vec<u32> = self.terms.iter().filter(|(_, t)| t.detect_due).map(|(id, _)| *id).collect();
        for id in ids {
            self.detect(id);
        }
    }

    /// What the agent's screen says it's doing; tell the window when that changes.
    fn detect(&mut self, id: u32) {
        // An agent that just started may have printed only once: check it's still the same program.
        if self.terms.get(&id).is_some_and(|t| t.last_probe.elapsed() > DETECT_EVERY) {
            self.probe(id);
        }
        let Some(t) = self.terms.get_mut(&id) else { return };
        t.detect_due = false;
        t.last_detect = Instant::now();
        let Some(m) = t.info.agent.as_deref().and_then(crate::detect::manifest) else { return };
        // The visible screen, not the scrollback the user may have scrolled to.
        let lines: Vec<String> = t.vt.text().lines().map(String::from).collect();
        let Some((s, _)) = m.detect(&lines, t.title.as_deref().unwrap_or("")) else { return };
        if t.screen != Some(s) {
            t.screen = Some(s);
            t.info.screen = Some(s.as_str().to_string());
            self.send(STATE, id, s.as_str().as_bytes());
        }
    }
}
