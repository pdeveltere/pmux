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

/// How many extra lines a link may run onto when a program wraps it with hard newlines.
const MAX_URL_WRAPS: usize = 16;
// File lookup tries every combination of rows on both sides of the click.
const MAX_PATH_WRAPS: usize = 3;

/// A Markdown destination can span hard newlines in a rendered diff. Require the
/// closing delimiter so an ordinary URL at the end of a line never absorbs prose.
fn wrapped_destination(lines: &[String], idx: usize, at: usize) -> Option<Link> {
    for start in (idx.saturating_sub(MAX_URL_WRAPS)..=idx).rev() {
        let Some((prefix, head)) = lines[start].rsplit_once("](") else { continue };
        let head = head.trim_end();
        if !["https://", "http://", "file://"].iter().any(|scheme| head.starts_with(scheme) || scheme.starts_with(head))
            || head.chars().any(stop)
        {
            continue;
        }
        // Claude Code repeats the diff sign in the same column on continuation rows.
        let gutter = prefix
            .chars()
            .enumerate()
            .find(|(_, c)| !c.is_whitespace() && !c.is_ascii_digit())
            .filter(|(_, c)| matches!(c, '+' | '-'));
        let mut hit =
            idx == start && (prefix.chars().count() + 2..lines[start].trim_end().chars().count()).contains(&at);
        let mut url = head.to_owned();
        for (row, line) in lines.iter().enumerate().skip(start + 1).take(MAX_URL_WRAPS) {
            let mut tail = line.trim_start();
            if let Some((col, sign)) = gutter {
                if line.chars().take_while(|c| c.is_whitespace()).count() == col {
                    let Some(rest) = tail.strip_prefix(sign) else { break };
                    tail = rest.trim_start();
                }
            }
            let offset = line[..line.len() - tail.len()].chars().count();
            let tail = tail.trim_end();
            let end = tail.find(stop).unwrap_or(tail.len());
            let part = &tail[..end];
            if tail.is_empty() {
                break;
            }
            hit |= idx == row && (offset..offset + part.chars().count()).contains(&at);
            url.push_str(part);
            if end < tail.len() {
                if hit
                    && tail[end..].starts_with(')')
                    && url.split_once("://").is_some_and(|(scheme, rest)| {
                        matches!(scheme, "http" | "https" | "file") && !rest.is_empty() && !rest.contains("://")
                    })
                {
                    return Some(Link::Url(url));
                }
                break;
            }
        }
    }
    None
}

/// The link at char `at` of `lines[idx]`. Programs that lay out their own text (Claude Code,
/// for one) break a long path with real newlines, so the terminal can't tell it wrapped: the
/// longest existing path made by joining the clicked line with its neighbours (indents trimmed)
/// wins over the piece on the clicked line alone.
pub fn find_wrapped(lines: &[String], idx: usize, at: usize, root: &Path) -> Option<Link> {
    if let Some(link) = wrapped_destination(lines, idx, at) {
        return Some(link);
    }
    let base = find(&lines[idx], at, root);
    let mut best = base.as_ref().and_then(|l| match l {
        Link::File { path, .. } => Some(path.as_os_str().len()),
        Link::Url(_) => None,
    });
    if matches!(base, Some(Link::Url(_))) {
        return base;
    }
    let mut out = base;
    for b in 0..=idx.min(MAX_PATH_WRAPS) {
        for f in 0..lines.len().saturating_sub(idx + 1).min(MAX_PATH_WRAPS) + 1 {
            if b == 0 && f == 0 {
                continue;
            }
            let (mut text, mut cat) = (String::new(), 0);
            for (i, l) in lines[idx - b..=idx + f].iter().enumerate() {
                let lead = l.chars().take_while(|c| c.is_whitespace()).count();
                if i == b {
                    cat = text.chars().count() + at.saturating_sub(lead);
                }
                text.push_str(l.trim());
            }
            if let Some(Link::File { path, line, col }) = find(&text, cat, root) {
                if best.is_none_or(|n| path.as_os_str().len() > n) {
                    best = Some(path.as_os_str().len());
                    out = Some(Link::File { path, line, col });
                }
            }
        }
    }
    out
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
        // The logical line (soft-wrapped rows) holding row `l`: its first and last rows.
        let logical = |l: i32| {
            let (mut first, mut last) = (l, l);
            while first > top && wraps(first - 1) {
                first -= 1;
            }
            while last < bottom && wraps(last) {
                last += 1;
            }
            (first, last)
        };
        let mut at = 0;
        let text = |(first, last): (i32, i32), at: &mut usize| {
            let mut text = String::new();
            for l in first..=last {
                for c in 0..cols {
                    let cell = &g[Line(l)][Column(c)];
                    if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                        continue;
                    }
                    if Line(l) == pt.line && Column(c) == pt.column {
                        *at = text.chars().count();
                    }
                    text.push(cell.c);
                }
            }
            text
        };
        let here = logical(pt.line.0);
        let mut lines = vec![text(here, &mut at)];
        let (mut up, mut down) = (here, here);
        let mut idx = 0;
        for _ in 0..MAX_URL_WRAPS {
            if up.0 > top {
                up = logical(up.0 - 1);
                lines.insert(0, text(up, &mut 0));
                idx += 1;
            }
            if down.1 < bottom {
                down = logical(down.1 + 1);
                lines.push(text(down, &mut 0));
            }
        }
        find_wrapped(&lines, idx, at, &p.view)
    }

    /// Open a link: URLs in the browser, files in an editor tab (at their line), folders in Finder.
    pub(super) fn open_link(&mut self, link: Link) {
        match link {
            Link::Url(u) => open_external(&u),
            Link::File { path, .. } if path.is_dir() || is_web_page(&path) => {
                open_external(&path.display().to_string());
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
pub(super) fn is_web_page(path: &Path) -> bool {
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
    use super::{Link, find, find_wrapped};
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

    #[test]
    fn long_markdown_url_in_narrow_pane() {
        let url = "https://docs.aws.amazon.com/AmazonElastiCache/latest/dg/WhatIs.deployment.html?utm_source=pmux&utm_medium=terminal&utm_campaign=testing_very_long_markdown_urls_that_wrap_across_multiple_terminal_lines&test_parameter=abcdefghijklmnopqrstuvwxyz0123456789";
        let label = "[Redis documentation](";
        let text = format!("{label}{url})");
        for width in [25, 40, 60, 80] {
            let lines: Vec<_> =
                text.as_bytes().chunks(width).map(|chunk| String::from_utf8(chunk.to_vec()).unwrap()).collect();
            for pos in label.len()..text.len() - 1 {
                assert_eq!(
                    find_wrapped(&lines, pos / width, pos % width, Path::new(".")),
                    Some(Link::Url(url.into())),
                    "width {width}, position {pos}"
                );
            }
        }
    }

    #[test]
    fn wrapped_markdown_url_in_diff() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let lines = [
            " 16 +[requires clients that support it](https://docs.aws.amazon.com/AmazonElastiCa    ".into(),
            "    +che/latest/dg/WhatIs.deployment.html), so".into(),
        ];
        let want =
            Some(Link::Url("https://docs.aws.amazon.com/AmazonElastiCache/latest/dg/WhatIs.deployment.html".into()));
        assert_eq!(find_wrapped(&lines, 0, 50, root), want);
        assert_eq!(find_wrapped(&lines, 1, 5, root), want);
        assert_eq!(find_wrapped(&lines, 1, 4, root), None);
        assert_eq!(find_wrapped(&lines, 1, 44, root), None);
        let lines = ["https://example.com".into(), "  next)".into()];
        assert_eq!(find_wrapped(&lines, 0, 5, root), Some(Link::Url("https://example.com".into())));
    }

    #[test]
    fn hard_wrapped_paths() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let lines: Vec<String> = ["see the /", "  src/app/li", "  nks.rs file", "next"].map(String::from).into();
        let want = Some(Link::File { path: root.join("src/app/links.rs"), line: None, col: None });
        assert_eq!(find_wrapped(&lines, 1, 3, root), want);
        assert_eq!(find_wrapped(&lines, 2, 3, root), want);
        let lines: Vec<String> = ["Cargo.toml", "  and more"].map(String::from).into();
        let want = Some(Link::File { path: root.join("Cargo.toml"), line: None, col: None });
        assert_eq!(find_wrapped(&lines, 0, 2, root), want);
    }
}
