//! `pmux wait`: block until a pane's agent stops working (or reaches given states), or until its
//! screen matches a pattern. The reply is held until then, so an orchestrating agent can
//! `pmux send %3 "…"; pmux wait %3; pmux read %3` without polling.
//!
//!   pmux wait <pane> [state…] [--timeout <secs>]   default states: idle waiting done error
//!   pmux wait <pane> --match <regex> [--timeout <secs>]
//!
//! Prints the state reached (or the matching line, or `exited`). Typed into just now (by `send`
//! or by hand) and not working yet: the agent hasn't picked the input up, so the wait goes on
//! until it has worked, or `PICKUP` has passed without it starting.
use super::{App, State};
use crate::api::Reply;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

/// How long input may sit before an agent starts working on it.
const PICKUP: Duration = Duration::from_secs(5);

pub enum Until {
    States(Vec<State>),
    Match(regex::Regex),
}

pub struct Wait {
    pane: u32,
    until: Until,
    deadline: Option<Instant>,
    /// When input arrived, if just before the wait began (see the module doc).
    fresh: Option<Instant>,
    /// The pane worked since the wait began.
    worked: bool,
    reply: Sender<Reply>,
}

impl App {
    /// `pmux wait …`: answer now if the condition holds, else keep the reply for `check_waits`.
    pub(super) fn api_wait(&mut self, args: &[String], caller: Option<&str>, reply: Sender<Reply>) {
        let mut pane = None;
        let mut states = Vec::new();
        let mut pattern = None;
        let mut timeout = None;
        let mut it = args.iter().skip(1);
        while let Some(a) = it.next() {
            match a.as_str() {
                "--timeout" => match it.next().and_then(|t| crate::api::parse_secs(t)) {
                    Some(t) => timeout = Some(t),
                    None => return send(&reply, Reply::err("--timeout takes seconds")),
                },
                "--match" => match it.next().map(|r| regex::Regex::new(r)) {
                    Some(Ok(re)) => pattern = Some(re),
                    Some(Err(e)) => return send(&reply, Reply::err(format!("bad pattern: {e}"))),
                    None => return send(&reply, Reply::err("--match takes a pattern")),
                },
                s if pane.is_none() => match self.resolve(s, caller) {
                    Some(id) => pane = Some(id),
                    None => return send(&reply, Reply::err(format!("no pane {s}"))),
                },
                s => match State::parse(s) {
                    Some(st) => states.push(st),
                    None => return send(&reply, Reply::err(format!("no state {s}: idle|waiting|done|error|working"))),
                },
            }
        }
        let Some(pane) = pane else {
            return send(&reply, Reply::err("usage: pmux wait <pane> [state…] [--match <regex>] [--timeout <secs>]"));
        };
        if pattern.is_none() && self.panes.get(&pane).is_some_and(|p| p.agent.is_none() && p.state.is_none()) {
            return send(&reply, Reply::err(format!("%{pane} runs no agent, so it has no state: wait with --match")));
        }
        let until = match (pattern, states.is_empty()) {
            (Some(re), true) => Until::Match(re),
            (Some(_), false) => return send(&reply, Reply::err("wait for states or --match, not both")),
            (None, true) => Until::States(vec![State::Idle, State::Waiting, State::Done, State::Error]),
            (None, false) => Until::States(states),
        };
        let now = Instant::now();
        let fresh = self.panes.get(&pane).map(|p| p.last_input).filter(|t| now - *t < PICKUP);
        self.waits.push(Wait {
            pane,
            until,
            deadline: timeout.and_then(|t| now.checked_add(t)),
            fresh,
            worked: false,
            reply,
        });
        self.check_waits();
    }

    /// Answer the waits whose condition holds (or whose time is up). Cheap: runs whenever the
    /// window is about to sleep.
    pub fn check_waits(&mut self) {
        if self.waits.is_empty() {
            return;
        }
        let now = Instant::now();
        let panes = &self.panes;
        self.waits.retain_mut(|w| {
            let Some(p) = panes.get(&w.pane) else {
                send(&w.reply, Reply::ok("exited"));
                return false;
            };
            let s = p.state();
            w.worked |= s == Some(State::Working);
            let done = match &w.until {
                Until::States(want) => {
                    let picked_up = w.worked || w.fresh.is_none_or(|t| now - t >= PICKUP);
                    s.filter(|s| picked_up && want.contains(s)).map(|s| s.as_str().to_string())
                }
                Until::Match(re) => p.vt.text().lines().find(|l| re.is_match(l)).map(String::from),
            };
            if let Some(out) = done {
                send(&w.reply, Reply::ok(out));
                return false;
            }
            if w.deadline.is_some_and(|d| now >= d) {
                send(&w.reply, Reply::err("timed out"));
                return false;
            }
            true
        });
    }

    /// When a wait needs looking at without any event: its timeout, or the end of `PICKUP`.
    pub fn waits_deadline(&self) -> Option<Instant> {
        self.waits.iter().flat_map(|w| [w.deadline, w.fresh.map(|t| t + PICKUP)]).flatten().min()
    }
}

fn send(to: &Sender<Reply>, r: Reply) {
    let _ = to.send(r);
}
