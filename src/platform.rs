//! Desktop integration through the platform's CLI tools (clipboard, file manager). No extra crates.
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

const MACOS: bool = cfg!(target_os = "macos");

/// Menu label for `reveal`.
pub const REVEAL_LABEL: &str = if MACOS { "Reveal in Finder" } else { "Open folder" };

/// Clipboard text (`pbpaste`, else `wl-paste` / `xclip`).
pub fn clipboard_get() -> Option<String> {
    let cmds: &[&[&str]] =
        if MACOS { &[&["pbpaste"]] } else { &[&["wl-paste", "-n"], &["xclip", "-o", "-selection", "clipboard"]] };
    cmds.iter().find_map(|c| {
        let o = Command::new(c[0]).args(&c[1..]).output().ok()?;
        o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
    })
}

/// Put `s` on the clipboard (`pbcopy`, else `wl-copy` / `xclip`).
pub fn clipboard_set(s: &str) {
    let cmds: &[&[&str]] = if MACOS { &[&["pbcopy"]] } else { &[&["wl-copy"], &["xclip", "-selection", "clipboard"]] };
    for c in cmds {
        if let Ok(mut ch) = Command::new(c[0]).args(&c[1..]).stdin(Stdio::piped()).spawn() {
            if let Some(mut i) = ch.stdin.take() {
                let _ = i.write_all(s.as_bytes());
            }
            let _ = ch.wait();
            return;
        }
    }
}

/// Move `p` to the Trash (macOS: NSFileManager; elsewhere `gio trash`, else `trash-put`).
pub fn trash(p: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::{NSFileManager, NSString, NSURL};
        let url = unsafe { NSURL::fileURLWithPath(&NSString::from_str(&p.to_string_lossy())) };
        unsafe { NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&url, None) }
            .map_err(|e| e.localizedDescription().to_string())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let cmds: &[&[&str]] = &[&["gio", "trash"], &["trash-put"]];
        for c in cmds {
            match Command::new(c[0]).args(&c[1..]).arg(p).output() {
                Ok(o) if o.status.success() => return Ok(()),
                Ok(o) => return Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
                Err(_) => continue,
            }
        }
        Err("no trash tool found (install gio or trash-cli)".into())
    }
}

/// Show `p` in the file manager: a file is selected in Finder; elsewhere its folder opens.
pub fn reveal(p: &Path) {
    let mut c = Command::new(if MACOS { "open" } else { "xdg-open" });
    if MACOS {
        if !p.is_dir() {
            c.arg("-R");
        }
        c.arg(p);
    } else if p.is_dir() {
        c.arg(p);
    } else if let Some(d) = p.parent() {
        c.arg(d);
    }
    let _ = c.spawn();
}
