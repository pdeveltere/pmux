//! The background part of pmux (`pmux hold`): owns every terminal so they keep running when the
//! window closes, crashes or is rebuilt. The window attaches over a Unix socket.
//!
//! One window at a time. On attach the holder sends `Welcome` (terminals + the window's saved
//! layout), then one `Screen` per terminal (its grid as bytes, see `Vt::dump`), then live output.
//!
//! Frame: tag u8, id u32 LE, len u32 LE, payload.
//!
//! Query replies the program expects from "the terminal" (cursor position, device attributes) are
//! answered here, never by the window, so there's exactly one answer.
//!
//! Handoff: a window of another build (`BUILD`) starts `pmux hold --takeover`, which attaches
//! like a window and sends `HANDOFF`. The old holder stops reading its terminals, sends their
//! state (`HANDOFF_STATE`, then one `SCREEN` each) and passes their PTY masters over the socket
//! (`SCM_RIGHTS`). The new holder reads them from there on and says `TAKEN`; the old one exits.
//! The processes never notice: they keep their PTYs. If the new holder goes away before `TAKEN`,
//! the old one carries on. That's how a rebuilt pmux keeps your terminals.
mod client;
mod handoff;
mod offline;
mod reap;
mod saved;
mod server;
mod wire;

use crate::pty;
use crate::term::Vt;
use alacritty_terminal::event::{Event as TEvent, WindowSize};
pub use client::*;
use handoff::*;
pub use saved::reopen_info;
use serde::{Deserialize, Serialize};
pub use server::run;
use server::*;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wire::*;

/// Bump when the frames or their payloads change: a window only attaches to a holder of its own version.
pub const VERSION: u32 = 2;

/// How often to check which process owns a terminal.
const PROBE_EVERY: Duration = Duration::from_millis(250);
/// An agent with no output for this long counts as idle (same as the window's heuristic).
const WORKING_QUIET: Duration = Duration::from_millis(1500);

// Window → holder.
const SPAWN: u8 = 1;
const INPUT: u8 = 2;
const RESIZE: u8 = 3;
const KILL: u8 = 4;
const LAYOUT: u8 = 5;
/// A terminal's title and explicit state changed (JSON `Meta`).
const META: u8 = 6;
/// The window moved a terminal to another view (JSON `Moved`).
const VIEW: u8 = 7;
/// From `pmux hold --takeover`: hand me your terminals.
const HANDOFF: u8 = 8;
/// From `pmux hold --takeover`: I have them, exit.
const TAKEN: u8 = 9;
// Holder → window.
const WELCOME: u8 = 101;
const SCREEN: u8 = 102;
const OUTPUT: u8 = 103;
const EXIT: u8 = 104;
const AGENT: u8 = 105;
const FAILED: u8 = 106;
/// What the screen says the agent is doing (`detect::Screen`, or empty: nothing known).
const STATE: u8 = 107;
/// Where the terminal is working now (a path): its shell `cd`ed, or its agent's hook said so.
const CWD: u8 = 108;
/// The terminals being handed over (JSON `Handoff`), followed by their screens and PTYs.
const HANDOFF_STATE: u8 = 109;

/// This build of pmux. A window that finds a holder of another build has it hand over.
pub const BUILD: &str = env!("PMUX_BUILD");

/// Look at an agent's screen at most this often while it prints.
const DETECT_EVERY: Duration = Duration::from_millis(100);

#[derive(Serialize, Deserialize, Clone)]
pub struct Spawn {
    pub cwd: PathBuf,
    pub view: PathBuf,
    pub rows: u16,
    pub cols: u16,
    pub env: Vec<(String, String)>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct TermInfo {
    pub id: u32,
    pub view: PathBuf,
    pub rows: u16,
    pub cols: u16,
    pub agent: Option<String>,
    #[serde(flatten)]
    pub meta: Meta,
    /// The agent produced output while no window was open: it's done, until looked at.
    pub worked: bool,
    /// What the screen says the agent is doing (see `detect`).
    #[serde(default)]
    pub screen: Option<String>,
    /// Where it's working, once that moved after it started (see `CWD`).
    #[serde(default)]
    pub cwd: Option<PathBuf>,
}

/// A terminal now belongs to another view, with the names `pmux ls` shows for it.
#[derive(Serialize, Deserialize)]
pub struct Moved {
    pub view: PathBuf,
    pub env: Vec<(String, String)>,
}

/// What `pmux title` and `pmux status` set. The background pmux keeps it, so it's right whether
/// it was set with the window open or closed.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
pub struct Meta {
    pub title: Option<String>,
    pub state: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Welcome {
    pub version: u32,
    pub layout: String,
    pub terms: Vec<TermInfo>,
    /// Lowest id not yet used (terminals opened with `pmux new` while no window was open).
    pub next_id: u32,
    /// The holder's `BUILD`; empty from holders that can't hand over.
    #[serde(default)]
    pub build: String,
}

/// The part of `Welcome` every version keeps, to decide what to do before parsing the rest.
#[derive(Deserialize)]
struct Hello {
    version: u32,
    #[serde(default)]
    build: String,
}

/// What a holder hands to its successor: everything about its terminals but their screens (sent
/// as `SCREEN` frames, in this order) and PTYs (passed as file descriptors, in this order).
/// Stays readable across versions: new fields get serde defaults.
#[derive(Serialize, Deserialize)]
struct Handoff {
    layout: String,
    next_id: u32,
    terms: Vec<Handed>,
}

#[derive(Serialize, Deserialize)]
struct Handed {
    info: TermInfo,
    spawn: Spawn,
    title: Option<String>,
    shell: i32,
    pgid: i32,
    argv: Vec<String>,
    session: Option<String>,
    shell_cwd: Option<PathBuf>,
    /// Its folder comes from its own hook (`pmux agent cwd`): don't also follow the process.
    #[serde(default)]
    hooked_cwd: bool,
}

pub fn sock_path() -> PathBuf {
    crate::api::sock_dir().join("hold.sock")
}

enum In {
    /// A window connected (generation, stream).
    Attach(u64, UnixStream),
    /// A frame from window `gen`.
    Frame(u64, u8, u32, Vec<u8>),
    /// Window `gen` disconnected.
    Detach(u64),
    Output(u32, Vec<u8>),
    Exit(u32),
    /// A terminal's reader stopped for a handoff (all its output was sent before this).
    Stopped(u32),
    /// A `pmux` command while no window is open.
    Api(crate::api::Request, Sender<crate::api::Reply>),
}

struct Term {
    vt: Vt,
    master: File,
    shell: i32,
    /// The shell is this process's child (reap it when it ends); not when it was handed over.
    ours: bool,
    pgid: i32,
    info: TermInfo,
    /// What it was started with (for `pmux new` beside it).
    spawn: Spawn,
    /// Set by the program (OSC 0/2).
    title: Option<String>,
    last_probe: Instant,
    last_output: Instant,
    /// The agent's command line, as it was started (for resuming it).
    argv: Vec<String>,
    /// The agent's session id, reported by its hook (`pmux hook claude`).
    session: Option<String>,
    screen: Option<crate::detect::Screen>,
    last_detect: Instant,
    /// Output arrived since the screen was last looked at.
    detect_due: bool,
    /// The shell's own folder when last probed: a change is a `cd`.
    shell_cwd: Option<PathBuf>,
    /// Its folder comes from its own hook (`pmux agent cwd`): don't also follow the process.
    hooked_cwd: bool,
}

impl Term {
    fn write(&mut self, b: &[u8]) {
        let _ = self.master.write_all(b);
    }

    /// The environment entry its processes carry: `PMUX_TAB`, or `PMUX_PANE` for a shell started
    /// before there was one.
    fn tab_var(&self) -> String {
        match self.spawn.env.iter().find(|(k, _)| k == TAB_VAR) {
            Some((_, v)) => reap::tab_var(v),
            None => format!("PMUX_PANE=%{}", self.info.id),
        }
    }
}

/// The variable that marks a tab's processes.
const TAB_VAR: &str = "PMUX_TAB";

struct Holder {
    terms: BTreeMap<u32, Term>,
    win: Option<(u64, UnixStream)>,
    layout: String,
    tx: Sender<In>,
    next_id: u32,
    /// When to look at screens that changed (throttled to `DETECT_EVERY`).
    due: Option<Instant>,
    /// Readable (one byte written) while a handoff wants every reader to stop: (read, write).
    stop: (RawFd, RawFd),
    /// A handoff in progress.
    handoff: Option<Handing>,
    /// Handed over: exit, leaving the sockets to the new holder.
    handed: bool,
    /// Terminals that worked unseen until the current window attached.
    unseen: Vec<u32>,
}

/// A handoff to the takeover holder attached as window `gen`.
struct Handing {
    gen: u64,
    /// Terminals whose reader hasn't stopped yet.
    pending: std::collections::BTreeSet<u32>,
    /// Everything was sent; waiting for `TAKEN`.
    sent: bool,
}
