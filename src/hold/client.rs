//! The window side: attach to the holder (starting or taking over one) and read what it sends.
use super::*;

/// Events the holder sends the window, after the welcome.
pub enum Msg {
    Output(u32, Vec<u8>),
    Exit(u32),
    Agent(u32, Option<String>),
    Screen(u32, Option<crate::detect::Screen>),
    Cwd(u32, PathBuf),
    Failed(String),
    Lost,
}

/// The window's connection to the holder. Cheap to clone; writes are whole frames.
#[derive(Clone)]
pub struct Link(Arc<Mutex<UnixStream>>);

/// Each terminal's id and its screen contents, as sent when a window attaches.
pub type Screens = Vec<(u32, Vec<u8>)>;

impl Link {
    fn send(&self, tag: u8, id: u32, payload: &[u8]) {
        if let Ok(mut s) = self.0.lock() {
            let _ = write_frame(&mut *s, tag, id, payload);
        }
    }
    pub fn spawn(&self, id: u32, s: &Spawn) {
        self.send(SPAWN, id, &crate::util::json(s));
    }
    pub fn input(&self, id: u32, bytes: &[u8]) {
        self.send(INPUT, id, bytes);
    }
    pub fn resize(&self, id: u32, rows: u16, cols: u16, xpx: u16, ypx: u16) {
        let p: Vec<u8> = [rows, cols, xpx, ypx].iter().flat_map(|v| v.to_le_bytes()).collect();
        self.send(RESIZE, id, &p);
    }
    pub fn kill(&self, id: u32) {
        self.send(KILL, id, &[]);
    }
    pub fn layout(&self, json: &str) {
        self.send(LAYOUT, 0, json.as_bytes());
    }
    pub fn meta(&self, id: u32, m: &Meta) {
        self.send(META, id, &crate::util::json(m));
    }
    pub fn moved(&self, id: u32, m: &Moved) {
        self.send(VIEW, id, &crate::util::json(m));
    }

    /// Attach to the holder, starting it if none runs. Returns the link, the welcome, each
    /// terminal's screen, and the stream that live events arrive on.
    /// A holder of another build hands its terminals to one of this build first.
    pub fn connect() -> Result<(Link, Welcome, Screens, UnixStream), String> {
        let mut took_over = false;
        let (mut s, p) = loop {
            let mut s = match UnixStream::connect(sock_path()) {
                Ok(s) => s,
                Err(_) => start(&[])?,
            };
            let (tag, _, p) = read_frame(&mut s).map_err(|e| format!("background pmux: {e}"))?;
            if tag != WELCOME {
                return Err("background pmux: bad welcome".into());
            }
            let h: Hello = serde_json::from_slice(&p).map_err(|e| format!("background pmux: {e}"))?;
            if !h.build.is_empty() && h.build != BUILD && !took_over {
                drop(s);
                take_over()?;
                took_over = true;
                continue;
            }
            if h.version != VERSION {
                return Err(format!(
                    "background pmux is version {}, this window {VERSION}, and too old to hand its terminals over: close them or `pkill -f 'pmux hold'`",
                    h.version
                ));
            }
            break (s, p);
        };
        let w: Welcome = serde_json::from_slice(&p).map_err(|e| format!("background pmux: {e}"))?;
        let mut screens = Vec::new();
        for _ in 0..w.terms.len() {
            let (tag, id, p) = read_frame(&mut s).map_err(|e| format!("background pmux: {e}"))?;
            if tag == SCREEN {
                screens.push((id, p));
            }
        }
        let r = s.try_clone().map_err(|e| e.to_string())?;
        Ok((Link(Arc::new(Mutex::new(s))), w, screens, r))
    }
}

/// Forward live events from the holder until it goes away.
pub fn pump(mut r: UnixStream, f: impl Fn(Msg) -> bool + Send + 'static) {
    std::thread::spawn(move || {
        while let Ok((tag, id, p)) = read_frame(&mut r) {
            let m = match tag {
                OUTPUT => Msg::Output(id, p),
                EXIT => Msg::Exit(id),
                AGENT => Msg::Agent(id, (!p.is_empty()).then(|| String::from_utf8_lossy(&p).into_owned())),
                STATE => Msg::Screen(id, crate::detect::Screen::parse(&String::from_utf8_lossy(&p))),
                CWD => Msg::Cwd(id, PathBuf::from(String::from_utf8_lossy(&p).into_owned())),
                FAILED => Msg::Failed(String::from_utf8_lossy(&p).into_owned()),
                _ => continue,
            };
            if !f(m) {
                return;
            }
        }
        f(Msg::Lost);
    });
}

/// `pmux hold` of this build, detached from this process (its own session, so it outlives the
/// window), logging to `hold.log`.
fn hold_cmd(args: &[&str]) -> Result<std::process::Command, String> {
    use std::os::unix::process::CommandExt;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = crate::api::sock_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // A fresh holder starts a fresh log; a takeover adds to its predecessor's.
    let mut log = File::options();
    match args.is_empty() {
        true => log.write(true).truncate(true),
        false => log.append(true),
    };
    let log = log.create(true).open(dir.join("hold.log")).map_err(|e| e.to_string())?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("hold").args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(log);
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    Ok(cmd)
}

/// Have the running holder hand its terminals to a new one of this build: start
/// `pmux hold --takeover` and wait until it serves them (it says so on stdout).
fn take_over() -> Result<(), String> {
    let mut cmd = hold_cmd(&["--takeover"])?;
    cmd.stdout(std::process::Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("start background pmux: {e}"))?;
    let mut said = String::new();
    let _ = child.stdout.take().map(|mut o| o.read_to_string(&mut said));
    std::thread::spawn(move || child.wait());
    match said.trim() {
        "ok" => Ok(()),
        _ => Err(format!(
            "new background pmux didn't take the terminals over (see {})",
            crate::api::sock_dir().join("hold.log").display()
        )),
    }
}

/// Start `pmux hold` detached from this process, and connect to it.
fn start(args: &[&str]) -> Result<UnixStream, String> {
    let mut child = hold_cmd(args)?.spawn().map_err(|e| format!("start background pmux: {e}"))?;
    std::thread::spawn(move || child.wait());
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        if let Ok(s) = UnixStream::connect(sock_path()) {
            return Ok(s);
        }
        if Instant::now() > until {
            return Err("background pmux didn't start (see /tmp/pmux-$UID/hold.log)".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
