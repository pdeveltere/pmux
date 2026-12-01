//! Links in terminals: ⌘-click a URL to open it in the browser, or a file path (with an optional
//! `:line:col`, as compilers and agents print them) to open it in an editor tab at that line. HTML
//! files open in the browser instead.
//! OSC 8 hyperlinks count too. Holding ⌘ over one shows the pointer cursor.
//!
//! Relative paths resolve against the pane's worktree (where agents and tools print them from).
use super::App;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use std::path::{Path, PathBuf};

/// What a ⌘-click opens.
#[derive(Debug, PartialEq)]
pub enum Link {
    Url(String),
    File { path: PathBuf, line: Option<usize>, col: Option<usize> },
}

/// Characters that end a link or path (besides whitespace).
fn stop(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | ',' | ';')
}

/// The link in `text` around char index `at`, resolving paths against `root`.
pub fn find(text: &str, at: usize, root: &Path) -> Option<Link> {
    let chars: Vec<char> = text.chars().collect();
    if at >= chars.len() || stop(chars[at]) {
        return None;
    }
    let mut a = at;
    while a > 0 && !stop(chars[a - 1]) {
        a -= 1;
    }
    let mut b = at + 1;
    while b < chars.len() && !stop(chars[b]) {
        b += 1;
    }
    let tok: String = chars[a..b].iter().collect();
    // Sentence punctuation after a link isn't part of it.
    let tok = tok.trim_end_matches(['.', ':', '!', '?']);
    if let Some(i) = tok.find("://") {
        let scheme = &tok[..i];
        if matches!(scheme, "http" | "https" | "file") && tok.len() > i + 3 {
            return Some(Link::Url(tok.to_string()));
        }
        return None;
    }
    file_link(tok, root)
}

/// `path[:line[:col]]`, if that file (or folder) exists.
fn file_link(tok: &str, root: &Path) -> Option<Link> {
    let mut parts = tok.splitn(3, ':');
    let p = parts.next()?;
    let line = parts.next().and_then(|n| n.parse::<usize>().ok());
    let col = parts.next().and_then(|n| n.trim_end_matches(':').parse::<usize>().ok());
    let p = p.strip_prefix("a/").or_else(|| p.strip_prefix("b/")).filter(|_| !Path::new(p).exists()).unwrap_or(p);
    if p.is_empty() || p == "." || p == ".." {
        return None;
    }
    let path = if let Some(rest) = p.strip_prefix("~/") { crate::config::home().join(rest) } else { root.join(p) };
    path.exists().then_some(Link::File { path, line: line.filter(|n| *n > 0), col: col.filter(|n| *n > 0) })
}

impl App {
    /// The link at grid point `pt` of terminal pane `id`: an OSC 8 hyperlink, or a URL or file
    /// path in its text (the whole logical line, when it wraps).
    pub(super) fn link_at(&self, id: u32, pt: Point) -> Option<Link> {
        let p = self.panes.get(&id)?;
        let g = p.vt.term.grid();
        let cell = &g[pt];
        if let Some(h) = cell.hyperlink() {
            return Some(Link::Url(h.uri().to_string()));
        }
        let cols = g.columns();
        let top = -(g.history_size() as i32);
        let bottom = g.screen_lines() as i32 - 1;
        let wraps = |l: i32| g[Line(l)][Column(cols - 1)].flags.contains(Flags::WRAPLINE);
        let mut first = pt.line.0;
        while first > top && wraps(first - 1) {
            first -= 1;
        }
        let mut last = pt.line.0;
        while last < bottom && wraps(last) {
            last += 1;
        }
        let mut text = String::new();
        let mut at = 0;
        for l in first..=last {
            for c in 0..cols {
                let cell = &g[Line(l)][Column(c)];
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    continue;
                }
                if Line(l) == pt.line && Column(c) == pt.column {
                    at = text.chars().count();
                }
                text.push(cell.c);
            }
        }
        find(&text, at, &p.view)
    }

    /// Open a link: URLs in the browser, files in an editor tab (at their line), folders in Finder.
    pub(super) fn open_link(&mut self, link: Link) {
        match link {
            Link::Url(u) => open_external(&u),
            Link::File { path, .. } if path.is_dir() || is_web_page(&path) => {
                open_external(&path.display().to_string())
            }
            Link::File { path, line, col } => {
                let Some(view) = self.current.clone() else { return };
                match self.open_file_in(&view, &path) {
                    Ok(id) => {
                        self.focus_panes();
                        if let (Some(l), Some(e)) = (line, self.panes.get_mut(&id).and_then(|p| p.editor.as_mut())) {
                            e.set_cursor(crate::editor::Pos::new(l - 1, col.map_or(0, |c| c - 1)), false);
                            self.reveal_cursor();
                        }
                    }
                    Err(e) => self.say(format!("can't open {}: {e}", crate::util::file_name(&path))),
                }
            }
        }
    }
}

/// HTML files (reports, artifacts an agent wrote) are meant to be viewed, so they open in the browser.
fn is_web_page(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "html" | "htm" | "xhtml"))
}

fn open_external(what: &str) {
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(not(target_os = "macos"))]
    let cmd = "xdg-open";
    let _ = std::process::Command::new(cmd).arg(what).spawn().map(|mut c| std::thread::spawn(move || c.wait()));
}

#[cfg(test)]
mod tests {
    use super::{find, Link};
    use std::path::Path;

    #[test]
    fn urls_and_paths() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let t = "see https://example.com/a?b=1. then";
        assert_eq!(find(t, 6, root), Some(Link::Url("https://example.com/a?b=1".into())));
        let t = "error at src/main.rs:12:5: oops";
        assert_eq!(
            find(t, 12, root),
            Some(Link::File { path: root.join("src/main.rs"), line: Some(12), col: Some(5) })
        );
        let t = "(Cargo.toml)";
        assert_eq!(find(t, 3, root), Some(Link::File { path: root.join("Cargo.toml"), line: None, col: None }));
        assert_eq!(find("no/such/file.rs:3", 2, root), None);
        assert_eq!(find("plain words", 2, root), None);
        let t = "--- a/src/main.rs";
        assert_eq!(find(t, 8, root), Some(Link::File { path: root.join("src/main.rs"), line: None, col: None }));
    }
}
