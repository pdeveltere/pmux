//! Handing the terminals over to a new holder.
use super::*;

/// What the takeover holder got from the old one, before it says `TAKEN`.
pub(super) struct Taken {
    conn: UnixStream,
    state: Handoff,
    screens: Vec<Vec<u8>>,
    masters: Vec<File>,
}

/// Ask the running holder (connected as `s`) for its terminals.
pub(super) fn receive(mut s: UnixStream) -> Result<Taken, String> {
    let e = |e: io::Error| e.to_string();
    s.set_read_timeout(Some(Duration::from_secs(10))).map_err(e)?;
    let (tag, _, p) = read_frame(&mut s).map_err(e)?;
    let hello: Hello = if tag == WELCOME {
        serde_json::from_slice(&p).map_err(|e| e.to_string())?
    } else {
        return Err("bad welcome".into());
    };
    if hello.build.is_empty() {
        return Err("the running background pmux is too old to hand its terminals over".into());
    }
    write_frame(&mut s, HANDOFF, 0, &[]).map_err(e)?;
    // Its screens and live output as a window still come first.
    let state: Handoff = loop {
        let (tag, _, p) = read_frame(&mut s).map_err(e)?;
        if tag == HANDOFF_STATE {
            break serde_json::from_slice(&p).map_err(|e| e.to_string())?;
        }
    };
    let mut screens = Vec::with_capacity(state.terms.len());
    while screens.len() < state.terms.len() {
        let (tag, _, p) = read_frame(&mut s).map_err(e)?;
        if tag == SCREEN {
            screens.push(p);
        }
    }
    let masters = recv_fds(&s, state.terms.len()).map_err(e)?;
    Ok(Taken { conn: s, state, screens, masters })
}

impl Holder {
    /// The takeover holder (window `gen`) asked for the terminals: stop every reader, so no output
    /// is read here that the new holder wouldn't see; the rest happens in `finish_handoff`.
    pub(super) fn begin_handoff(&mut self, gen: u64) {
        eprintln!("pmux hold: handing {} terminals over", self.terms.len());
        // Attaching counted as looking at them; the takeover holder isn't a window.
        for id in std::mem::take(&mut self.unseen) {
            if let Some(t) = self.terms.get_mut(&id) {
                t.info.worked = true;
            }
        }
        self.handoff = Some(Handing { gen, pending: self.terms.keys().copied().collect(), sent: false });
        unsafe { libc::write(self.stop.1, [1u8].as_ptr().cast(), 1) };
        self.reader_done(0);
    }

    /// Terminal `id`'s reader stopped or ended; once all have, send everything over.
    pub(super) fn reader_done(&mut self, id: u32) {
        let Some(h) = &mut self.handoff else { return };
        h.pending.remove(&id);
        if h.pending.is_empty() && !h.sent {
            h.sent = true;
            if let Err(e) = self.finish_handoff() {
                eprintln!("pmux hold: handoff: {e}");
                self.abort_handoff();
            }
        }
    }

    /// Every reader stopped and its output was fed to the screens: send the state, the screens
    /// and the PTYs. The new holder answers `TAKEN`.
    fn finish_handoff(&mut self) -> io::Result<()> {
        self.save();
        let state = Handoff {
            layout: self.layout.clone(),
            next_id: self.next_id,
            terms: self
                .terms
                .values()
                .map(|t| Handed {
                    info: t.info.clone(),
                    spawn: t.spawn.clone(),
                    title: t.title.clone(),
                    shell: t.shell,
                    pgid: t.pgid,
                    argv: t.argv.clone(),
                    session: t.session.clone(),
                    shell_cwd: t.shell_cwd.clone(),
                    hooked_cwd: t.hooked_cwd,
                })
                .collect(),
        };
        let Some((_, s)) = &mut self.win else { return Err(io::ErrorKind::NotConnected.into()) };
        write_frame(s, HANDOFF_STATE, 0, &crate::util::json(&state))?;
        for (id, t) in &self.terms {
            write_frame(s, SCREEN, *id, &t.vt.dump(t.title.as_deref()))?;
        }
        let fds: Vec<RawFd> = self.terms.values().map(|t| t.master.as_raw_fd()).collect();
        send_fds(s, &fds)
    }

    /// The new holder went away before taking the terminals: carry on reading them here.
    pub(super) fn abort_handoff(&mut self) {
        let Some(h) = self.handoff.take() else { return };
        eprintln!("pmux hold: handoff failed: keeping the terminals");
        let mut b = [0u8; 16];
        while unsafe { libc::read(self.stop.0, b.as_mut_ptr().cast(), b.len()) } > 0 {}
        // Readers still pending are still running, or about to send `Stopped` (and be restarted
        // then): restart the ones that stopped.
        let stopped: Vec<u32> = self.terms.keys().filter(|id| !h.pending.contains(id)).copied().collect();
        for id in stopped {
            self.restart_reader(id);
        }
    }

    pub(super) fn restart_reader(&mut self, id: u32) {
        let Some(t) = self.terms.get(&id) else { return };
        if let Ok(r) = t.master.try_clone() {
            read_term(id, r, t.ours.then_some(t.shell), self.stop.0, self.tx.clone());
        }
    }

    /// Takeover: serve the terminals the old holder sent, then tell it to go, and wait until it has.
    pub(super) fn adopt(&mut self, t: Taken) -> Result<(), String> {
        let Taken { mut conn, state, screens, masters } = t;
        let long_ago = Instant::now().checked_sub(Duration::from_secs(60)).unwrap();
        for ((h, screen), master) in state.terms.into_iter().zip(screens).zip(masters) {
            let id = h.info.id;
            let mut vt = Vt::new(h.info.cols as usize, h.info.rows as usize);
            vt.feed(&screen);
            let r = master.try_clone().map_err(|e| e.to_string())?;
            let parsed = h.info.screen.as_deref().and_then(crate::detect::Screen::parse);
            self.terms.insert(
                id,
                Term {
                    vt,
                    master,
                    shell: h.shell,
                    ours: false,
                    pgid: h.pgid,
                    info: h.info,
                    spawn: h.spawn,
                    title: h.title,
                    last_probe: long_ago,
                    last_output: long_ago,
                    argv: h.argv,
                    session: h.session,
                    screen: parsed,
                    last_detect: long_ago,
                    detect_due: false,
                    shell_cwd: h.shell_cwd,
                    hooked_cwd: h.hooked_cwd,
                },
            );
            read_term(id, r, None, self.stop.0, self.tx.clone());
        }
        self.layout = state.layout;
        self.next_id = state.next_id;
        write_frame(&mut conn, TAKEN, 0, &[]).map_err(|e| e.to_string())?;
        // It exits on `TAKEN`, closing the connection; until then it still owns the sockets.
        let mut b = [0u8; 4096];
        while matches!(conn.read(&mut b), Ok(n) if n > 0) {}
        eprintln!("pmux hold: took {} terminals over", self.terms.len());
        Ok(())
    }
}
