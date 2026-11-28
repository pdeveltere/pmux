//! Find in a terminal (⌘F): a bar over the top of the pane that searches the scrollback and
//! the screen. Enter steps to the next older match, ⇧Enter (or ⌘⇧G) to the next newer one, ⌘G
//! older again; ⌥⌘C toggles match case; Esc closes. The current match is the terminal's
//! selection, so ⌘C copies it; the other matches on screen are highlighted.
//!
//! Matches are found per row, on demand: the visible rows when drawing, all of them when
//! stepping or counting. Nothing is kept that output would make stale, apart from where the
//! current match is.
use super::{App, Focus};
use crate::input;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use winit::event::KeyEvent;
use winit::keyboard::NamedKey;

type Term = alacritty_terminal::Term<crate::term::Listener>;

/// Find in terminals is off for now: ⌘F goes to the terminal like any other key.
const ENABLED: bool = false;

#[derive(Default)]
pub struct TermFind {
    pub query: String,
    pub case: bool,
    /// The current match: row counted from the top of the scrollback, and column.
    cur: Option<(usize, usize)>,
    /// (number of the current match, total), as of the last search.
    pub count: Option<(usize, usize)>,
}

/// Row `l`'s characters, one per column (wide-character spacers as NUL, so columns line up).
fn row_chars(t: &Term, l: Line, case: bool) -> Vec<char> {
    let g = t.grid();
    (0..g.columns())
        .map(|c| {
            let cell = &g[l][Column(c)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                '\0'
            } else if case {
                cell.c
            } else {
                cell.c.to_lowercase().next().unwrap_or(cell.c)
            }
        })
        .collect()
}

/// Columns where `q` starts in `row` (not overlapping).
fn row_matches(row: &[char], q: &[char]) -> Vec<usize> {
    let mut out = Vec::new();
    if q.is_empty() || q.len() > row.len() {
        return out;
    }
    let mut c = 0;
    while c + q.len() <= row.len() {
        if row[c..c + q.len()] == *q {
            out.push(c);
            c += q.len();
        } else {
            c += 1;
        }
    }
    out
}

impl TermFind {
    fn needle(&self) -> Vec<char> {
        if self.case {
            self.query.chars().collect()
        } else {
            self.query.to_lowercase().chars().collect()
        }
    }

    /// Matches on row `l`, as (start column, length), for highlighting.
    pub fn on_row(&self, t: &Term, l: Line) -> Vec<(usize, usize)> {
        let q = self.needle();
        row_matches(&row_chars(t, l, self.case), &q).into_iter().map(|c| (c, q.len())).collect()
    }
}

/// Every match, oldest first, as (row from the top of the scrollback, column).
fn all_matches(t: &Term, f: &TermFind) -> Vec<(usize, usize)> {
    let q = f.needle();
    let g = t.grid();
    let hist = g.history_size() as i32;
    let mut out = Vec::new();
    for l in -hist..g.screen_lines() as i32 {
        for c in row_matches(&row_chars(t, Line(l), f.case), &q) {
            out.push(((l + hist) as usize, c));
        }
    }
    out
}

impl App {
    /// The focused pane, if it's a terminal with its find bar open and the keyboard.
    pub(super) fn focused_term_find(&self) -> Option<u32> {
        let id = self.focused().filter(|_| self.focus == Focus::Panes)?;
        self.panes.get(&id).filter(|p| p.is_term() && p.find.is_some()).map(|_| id)
    }

    /// ⌘ keys for a terminal's find bar; true when handled.
    pub(super) fn term_find_cmd_key(&mut self, ch: Option<char>) -> bool {
        if !ENABLED {
            return false;
        }
        let Some(id) = self.focused().filter(|_| self.focus == Focus::Panes) else { return false };
        if !self.panes.get(&id).is_some_and(super::Pane::is_term) {
            return false;
        }
        let open = self.panes[&id].find.is_some();
        match ch.map(|c| c.to_ascii_lowercase()) {
            Some('f') if !self.mods.shift_key() => {
                if !open {
                    // Seed with a one-line selection, as editors do.
                    let seed = self.panes[&id].vt.term.selection_to_string().filter(|s| !s.contains('\n'));
                    let p = self.panes.get_mut(&id).expect("focused pane");
                    p.find = Some(TermFind { query: seed.unwrap_or_default(), ..TermFind::default() });
                    self.term_find_search(id);
                }
                true
            }
            Some('g') if open => {
                self.term_find_step(id, self.mods.shift_key());
                true
            }
            Some('c') if open && self.mods.alt_key() => {
                if let Some(f) = self.panes.get_mut(&id).and_then(|p| p.find.as_mut()) {
                    f.case = !f.case;
                }
                self.term_find_search(id);
                true
            }
            _ => false,
        }
    }

    /// A key while the find bar is open.
    pub(super) fn term_find_key(&mut self, id: u32, k: &KeyEvent, ch: Option<char>) {
        let Some(f) = self.panes.get_mut(&id).and_then(|p| p.find.as_mut()) else { return };
        match input::named(k) {
            Some(NamedKey::Escape) => return self.term_find_close(id),
            Some(NamedKey::Enter) => return self.term_find_step(id, self.mods.shift_key()),
            Some(NamedKey::Backspace) => {
                f.query.pop();
            }
            _ => match ch.filter(|c| !c.is_control()) {
                Some(c) if !self.mods.control_key() => f.query.push(c),
                _ => return,
            },
        }
        self.term_find_search(id);
    }

    /// Pasted into the find bar.
    pub(super) fn term_find_paste(&mut self, id: u32, s: &str) {
        if let Some(f) = self.panes.get_mut(&id).and_then(|p| p.find.as_mut()) {
            f.query.push_str(s.lines().next().unwrap_or(""));
        }
        self.term_find_search(id);
    }

    /// The query changed: go to the newest match.
    fn term_find_search(&mut self, id: u32) {
        if let Some(f) = self.panes.get_mut(&id).and_then(|p| p.find.as_mut()) {
            f.cur = None;
        }
        self.term_find_step(id, false);
    }

    /// Go to the next match: older (`newer` false) or newer, wrapping around.
    fn term_find_step(&mut self, id: u32, newer: bool) {
        let Some(p) = self.panes.get_mut(&id) else { return };
        let Some(f) = p.find.as_mut() else { return };
        let term = &mut p.vt.term;
        let all = if f.query.is_empty() { Vec::new() } else { all_matches(term, f) };
        let next = match (f.cur, newer) {
            (_, _) if all.is_empty() => None,
            (None, _) => all.len().checked_sub(1),
            (Some(c), false) => all.iter().rposition(|m| *m < c).or(Some(all.len() - 1)),
            (Some(c), true) => all.iter().position(|m| *m > c).or(Some(0)),
        };
        f.cur = next.map(|i| all[i]);
        f.count = (!f.query.is_empty()).then(|| (next.map_or(0, |i| i + 1), all.len()));
        let len = f.needle().len();
        term.selection = None;
        let Some((row, col)) = f.cur else { return };
        let hist = term.grid().history_size() as i32;
        let line = Line(row as i32 - hist);
        let mut sel = Selection::new(SelectionType::Simple, Point::new(line, Column(col)), Side::Left);
        sel.update(Point::new(line, Column(col + len - 1)), Side::Right);
        term.selection = Some(sel);
        // Scroll it into view, a few rows from the top when going back.
        let lines = term.screen_lines() as i32;
        let off = term.grid().display_offset() as i32;
        let (top, bottom) = (-off, lines - 1 - off);
        let want = if line.0 < top + 1 {
            (-line.0 + 2).min(hist)
        } else if line.0 > bottom {
            (lines - 1 - line.0).max(0)
        } else {
            off
        };
        term.scroll_display(Scroll::Delta(want - off));
    }

    /// Esc: close the bar, drop the selection, back to the bottom.
    fn term_find_close(&mut self, id: u32) {
        if let Some(p) = self.panes.get_mut(&id) {
            p.find = None;
            p.vt.term.selection = None;
            p.vt.term.scroll_display(Scroll::Bottom);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::row_matches;

    #[test]
    fn matches_in_a_row() {
        let row: Vec<char> = "abcabcab".chars().collect();
        let q: Vec<char> = "ab".chars().collect();
        assert_eq!(row_matches(&row, &q), vec![0, 3, 6]);
        let q: Vec<char> = "aa".chars().collect();
        assert!(row_matches(&"aaaa".chars().collect::<Vec<_>>(), &q) == vec![0, 2]);
        assert!(row_matches(&row, &[]).is_empty());
    }
}
