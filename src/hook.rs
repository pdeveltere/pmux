//! Agent hooks: the agent tells pmux which session runs in a terminal, so the background pmux can
//! resume it after a restart, and where it works, so its tab follows it into a worktree. Claude's
//! `SessionStart` hook reports the session id; `CwdChanged` (a `cd`) and `PostToolUse` of
//! `EnterWorktree`/`ExitWorktree` (which don't fire `CwdChanged`) report the folder. State comes
//! from the screen (`detect`), not hooks.
//!
//!   pmux integration install claude     add the hook to ~/.claude/settings.json
//!   pmux integration install opencode   add the plugin to ~/.config/opencode
//!   pmux integration uninstall claude|opencode   remove it
//!   pmux hook claude                    what the hook runs (reads the hook's JSON on stdin)
//!
//! Any other agent can report the same things itself: `pmux agent cwd <dir>` and
//! `pmux agent session <id>` speak the same protocol as the Claude hook.
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Our hook command. It does nothing outside pmux (`$PMUX_BIN` is set only in pmux terminals).
const CLAUDE_CMD: &str = r#"[ -n "$PMUX_BIN" ] && "$PMUX_BIN" hook claude; exit 0"#;
/// (event, matcher) pairs our hook runs on.
const EVENTS: &[(&str, Option<&str>)] = &[
    ("SessionStart", Some("startup|resume|clear|compact|fork")),
    ("CwdChanged", None),
    ("PostToolUse", Some("EnterWorktree|ExitWorktree")),
];

fn claude_settings() -> PathBuf {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".claude"));
    dir.join("settings.json")
}

fn is_ours(h: &Value) -> bool {
    h["command"].as_str().is_some_and(|c| c.contains("PMUX_BIN") && c.contains("hook claude"))
}

/// Drop our hook from every event's list (and entries it leaves empty). True if it was there.
fn remove(settings: &mut Value) -> bool {
    let Some(events) = settings.pointer_mut("/hooks").and_then(Value::as_object_mut) else { return false };
    let mut found = false;
    for list in events.values_mut().filter_map(Value::as_array_mut) {
        let before = list.len();
        let mut had = false;
        for entry in list.iter_mut() {
            if let Some(hs) = entry["hooks"].as_array_mut() {
                let n = hs.len();
                hs.retain(|h| !is_ours(h));
                had |= hs.len() != n;
            }
        }
        if had {
            list.retain(|e| e["hooks"].as_array().is_none_or(|h| !h.is_empty()));
        }
        found |= had || list.len() != before;
    }
    found
}

fn install(settings: &mut Value) {
    remove(settings);
    if !settings.is_object() {
        *settings = json!({});
    }
    let hooks = settings.as_object_mut().unwrap().entry("hooks").or_insert_with(|| json!({}));
    let Some(hooks) = hooks.as_object_mut() else { return };
    for (event, matcher) in EVENTS {
        if let Value::Array(list) = hooks.entry(*event).or_insert_with(|| json!([])) {
            let mut e = json!({ "hooks": [{ "type": "command", "command": CLAUDE_CMD, "timeout": 5 }] });
            if let Some(m) = matcher {
                e["matcher"] = json!(m);
            }
            list.push(e);
        }
    }
}

/// `pmux integration install|uninstall claude|opencode`
pub fn integration(args: &[String]) -> i32 {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        ["install", "claude"] => claude_integration(true),
        ["uninstall", "claude"] => claude_integration(false),
        ["install", "opencode"] => opencode_integration(true),
        ["uninstall", "opencode"] => opencode_integration(false),
        _ => {
            eprintln!("usage: pmux integration install|uninstall claude|opencode");
            1
        }
    }
}

fn claude_integration(installing: bool) -> i32 {
    let path = claude_settings();
    let mut settings: Value = match std::fs::read_to_string(&path) {
        Ok(s) => match serde_json::from_str(&s) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("pmux: {} isn't valid JSON ({e}); not touching it", path.display());
                return 1;
            }
        },
        Err(_) => json!({}),
    };
    let msg = if installing {
        install(&mut settings);
        "installed: Claude reports its session and folder to pmux (new Claude sessions)"
    } else if remove(&mut settings) {
        "removed the pmux hook"
    } else {
        println!("no pmux hook in {}", path.display());
        return 0;
    };
    let mut out = serde_json::to_string_pretty(&settings).expect("a JSON value serializes");
    out.push('\n');
    if let Err(e) = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&path, out)) {
        eprintln!("pmux: {}: {e}", path.display());
        return 1;
    }
    println!("{msg} ({})", path.display());
    0
}

fn opencode_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"))
        .join("opencode")
}

fn opencode_plugin_dir() -> PathBuf {
    opencode_dir().join("plugins/pmux")
}

/// The plugin's server part: it carries the package; the TUI part does the work.
const OPENCODE_SERVER: &str = r#"// pmux: installed by `pmux integration install opencode`.
// The TUI part (tui.ts) makes OpenCode sessions follow their folder in pmux.
import { Plugin } from "@opencode/plugin"

export default Plugin.define({
  id: "pmux.follow",
  setup() {},
})
"#;

/// The plugin's TUI part: it runs in the terminal, so it has the pane's environment.
const OPENCODE_TUI: &str = r#"// pmux: installed by `pmux integration install opencode`.
// When the OpenCode session shown in this terminal moves to another folder, tell pmux,
// so its tab follows into that worktree (`pmux agent cwd <dir>`).
import { execFile } from "node:child_process"
import { Plugin } from "@opencode/plugin/tui"

const pane = process.env.PMUX_PANE
const bin = process.env.PMUX_BIN

function report(dir: string | undefined) {
  if (!pane || !bin || !dir) return
  execFile(bin, ["agent", "cwd", dir], { env: process.env }, () => {})
}

export default Plugin.define({
  id: "pmux.follow.tui",
  setup(context) {
    if (!pane || !bin) return
    const route = context.ui.router.current()
    if (route.type === "session") report(context.data.session.get(route.sessionID)?.location?.directory)
    return context.data.on("session.moved", (event) => {
      const now = context.ui.router.current()
      if (now.type === "session" && now.sessionID === event.data.sessionID) report(event.data.location.directory)
    })
  },
})
"#;

/// Add `entry` to `plugins` (once). False when it was already there, or there is no list to add to.
fn add_plugin(settings: &mut Value, entry: &str) -> bool {
    let Some(obj) = settings.as_object_mut() else { return false };
    let Some(list) = obj.entry("plugins").or_insert_with(|| json!([])).as_array_mut() else { return false };
    if list.iter().any(|p| p.as_str() == Some(entry)) {
        return false;
    }
    list.push(json!(entry));
    true
}

/// Drop `entry` from `plugins` (and the empty list). True when it was there.
fn remove_plugin(settings: &mut Value, entry: &str) -> bool {
    let Some(obj) = settings.as_object_mut() else { return false };
    let Some(list) = obj.get_mut("plugins").and_then(Value::as_array_mut) else { return false };
    let before = list.len();
    list.retain(|p| p.as_str() != Some(entry));
    let removed = list.len() != before;
    if removed && list.is_empty() {
        obj.remove("plugins");
    }
    removed
}

fn write_opencode_plugin(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("index.ts"), OPENCODE_SERVER)?;
    std::fs::write(dir.join("tui.ts"), OPENCODE_TUI)
}

/// Whether `dir` holds the plugin we wrote (not something the user made).
fn our_opencode_plugin(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("tui.ts")).is_ok_and(|s| s.starts_with("// pmux: installed by"))
}

fn opencode_integration(installing: bool) -> i32 {
    let dir = opencode_plugin_dir();
    let entry = dir.display().to_string();
    let config = opencode_dir().join("opencode.json");
    if !config.exists() && opencode_dir().join("opencode.jsonc").exists() {
        if installing {
            if let Err(e) = write_opencode_plugin(&dir) {
                eprintln!("pmux: {}: {e}", dir.display());
                return 1;
            }
        }
        eprintln!(
            "pmux: {} has comments: {} \"{entry}\" in its plugins by hand",
            opencode_dir().join("opencode.jsonc").display(),
            if installing { "add" } else { "remove" }
        );
        return 1;
    }
    let mut settings: Value = match std::fs::read_to_string(&config) {
        Ok(s) => match serde_json::from_str(&s) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("pmux: {} isn't valid JSON ({e}); not touching it", config.display());
                return 1;
            }
        },
        Err(_) => json!({}),
    };
    if !settings.is_object() {
        eprintln!("pmux: {} isn't a JSON object; not touching it", config.display());
        return 1;
    }
    if installing {
        if let Err(e) = write_opencode_plugin(&dir) {
            eprintln!("pmux: {}: {e}", dir.display());
            return 1;
        }
    }
    let listed = if installing { add_plugin(&mut settings, &entry) } else { remove_plugin(&mut settings, &entry) };
    if installing && !settings["plugins"].as_array().is_some_and(|l| l.iter().any(|p| p.as_str() == Some(&entry))) {
        eprintln!("pmux: {}: plugins isn't a list to add to; not touching it", config.display());
        return 1;
    }
    if listed {
        let mut out = serde_json::to_string_pretty(&settings).expect("a JSON value serializes");
        out.push('\n');
        if let Err(e) =
            config.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&config, out))
        {
            eprintln!("pmux: {}: {e}", config.display());
            return 1;
        }
    }
    if installing {
        println!("installed: OpenCode reports its session folder to pmux ({})", config.display());
    } else if our_opencode_plugin(&dir) {
        if let Err(e) = std::fs::remove_dir_all(&dir) {
            eprintln!("pmux: {}: {e}", dir.display());
            return 1;
        }
        println!("removed the pmux plugin ({})", config.display());
    } else if listed {
        println!("removed the pmux plugin from {}", config.display());
    } else {
        println!("no pmux integration in {}", config.display());
    }
    0
}

/// `pmux hook claude`: run by Claude's hook with its JSON on stdin. Always exits 0 and prints
/// nothing, so it can never get in Claude's way.
pub fn run(args: &[String]) -> i32 {
    if args.first().map(String::as_str) != Some("claude") {
        return 0;
    }
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    let Ok(v) = serde_json::from_str::<Value>(&input) else { return 0 };
    // Subagents run their own sessions inside the same terminal: only the main one counts.
    if v.get("agent_id").is_some_and(|a| !a.is_null()) {
        return 0;
    }
    let args: Vec<String> = match v["hook_event_name"].as_str() {
        Some("SessionStart") => v["session_id"].as_str().map(|sid| vec!["agent-session", "claude", sid]),
        Some("CwdChanged") => v["new_cwd"].as_str().or(v["cwd"].as_str()).map(|d| vec!["agent-cwd", "claude", d]),
        // After the tool ran, `cwd` is the folder it switched to.
        Some("PostToolUse") => v["cwd"].as_str().map(|d| vec!["agent-cwd", "claude", d]),
        _ => None,
    }
    .map(|a| a.into_iter().map(String::from).collect())
    .unwrap_or_default();
    let _ = ask(&args);
    0
}

/// Send one request to the background pmux (it keeps these, window open or not) and read the
/// reply. The caller is this terminal's pane.
fn ask(args: &[String]) -> std::io::Result<crate::api::Reply> {
    let pane = std::env::var("PMUX_PANE").map_err(|_| std::io::Error::other("not inside a pmux pane"))?;
    let mut s = std::os::unix::net::UnixStream::connect(crate::api::hold_sock())?;
    let req = crate::api::Request { caller: Some(pane), args: args.to_vec() };
    let mut msg = crate::util::json_str(&req);
    msg.push('\n');
    s.write_all(msg.as_bytes())?;
    let mut reply = String::new();
    s.read_to_string(&mut reply)?;
    serde_json::from_str(&reply).map_err(|e| std::io::Error::other(e.to_string()))
}

/// `pmux agent cwd <dir>` / `pmux agent session <id>`: what any agent's hook or plugin runs to
/// tell pmux where its session works and which session it is (Claude's hook does the same).
pub fn agent(args: &[String]) -> i32 {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let req: Vec<String> = match a.as_slice() {
        ["cwd", dir] => vec!["agent-cwd".into(), "agent".into(), (*dir).into()],
        ["session", id] => vec!["agent-session".into(), "agent".into(), (*id).into()],
        _ => {
            eprintln!("usage: pmux agent cwd <dir> | pmux agent session <id>");
            return 1;
        }
    };
    match ask(&req) {
        Ok(r) if r.ok => 0,
        Ok(r) => {
            eprintln!("pmux: {}", r.out);
            1
        }
        Err(e) => {
            eprintln!("pmux: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_is_idempotent_and_keeps_other_hooks() {
        let mut s = json!({"model": "opus", "hooks": {"PostToolUse": [{"matcher": "X", "hooks": [{"type": "command", "command": "other"}]}]}});
        install(&mut s);
        install(&mut s);
        assert_eq!(s["hooks"]["SessionStart"].as_array().unwrap().len(), 1);
        assert_eq!(s["hooks"]["CwdChanged"].as_array().unwrap().len(), 1);
        assert_eq!(s["hooks"]["PostToolUse"].as_array().unwrap().len(), 2);
        assert_eq!(s["hooks"]["PostToolUse"][0]["hooks"][0]["command"], "other");
        assert!(remove(&mut s));
        assert_eq!(s["hooks"]["SessionStart"].as_array().unwrap().len(), 0);
        assert_eq!(s["hooks"]["PostToolUse"].as_array().unwrap().len(), 1);
        assert_eq!(s["model"], "opus");
        let keys: Vec<&String> = s.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["model", "hooks"]);
    }

    #[test]
    fn opencode_plugin_entry_is_added_once_and_removed_cleanly() {
        let mut s = json!({"model": "x", "plugins": ["other@1"]});
        assert!(add_plugin(&mut s, "/p/pmux"));
        assert!(!add_plugin(&mut s, "/p/pmux"));
        assert_eq!(s["plugins"], json!(["other@1", "/p/pmux"]));
        assert!(remove_plugin(&mut s, "/p/pmux"));
        assert!(!remove_plugin(&mut s, "/p/pmux"));
        assert_eq!(s["plugins"], json!(["other@1"]));
        // The last entry gone: the empty list goes too, leaving the config as it was.
        assert!(remove_plugin(&mut s, "other@1"));
        assert!(s.get("plugins").is_none());
        assert_eq!(s["model"], "x");
        // A plugins value that isn't a list is left alone.
        let mut bad = json!({"plugins": "nope"});
        assert!(!add_plugin(&mut bad, "/p/pmux"));
        assert_eq!(bad["plugins"], "nope");
    }
}
