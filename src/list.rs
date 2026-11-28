//! A selectable list shown a window of `vis` rows at a time (⌘P results, project search hits):
//! the selection, the first visible row, and the keys that move them.
use crate::input;
use winit::event::KeyEvent;
use winit::keyboard::{ModifiersState, NamedKey};

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListNav {
    pub sel: usize,
    /// First visible row.
    pub top: usize,
}

impl ListNav {
    /// Move the selection `d` rows among `n` (wrapping or clamped) and scroll it into view.
    pub fn step(&mut self, d: isize, n: usize, vis: usize, wrap: bool) {
        if n > 0 {
            self.sel = step(self.sel, d, n, wrap);
            self.show(self.sel, self.sel, vis);
        }
    }

    /// Scroll as little as needed for rows `from..=to` to show, `to` winning if they don't fit.
    pub fn show(&mut self, from: usize, to: usize, vis: usize) {
        let vis = vis.max(1);
        if from < self.top {
            self.top = from;
        }
        if to >= self.top + vis {
            self.top = to + 1 - vis;
        }
    }

    /// Scroll `d` rows of `n`, keeping the window full.
    pub fn scroll(&mut self, d: isize, n: usize, vis: usize) {
        let max = n.saturating_sub(vis);
        self.top = self.top.saturating_add_signed(d).min(max);
    }
}

/// Index `sel` moved by `d` among `n` rows (`n > 0`): wrapping around, or clamped to the ends.
pub fn step(sel: usize, d: isize, n: usize, wrap: bool) -> usize {
    if wrap {
        (sel as isize + d).rem_euclid(n as isize) as usize
    } else {
        sel.saturating_add_signed(d).min(n - 1)
    }
}

/// How far a list key moves the selection: ↓/⌃N and ↑/⌃P a row, PageDown/PageUp a window of `vis`.
pub fn key_step(k: &KeyEvent, m: ModifiersState, vis: usize) -> Option<isize> {
    let ctrl = m.control_key().then(|| input::base_char(k, ModifiersState::empty())).flatten();
    match (input::named(k), ctrl) {
        (Some(NamedKey::ArrowDown), _) | (_, Some('n')) => Some(1),
        (Some(NamedKey::ArrowUp), _) | (_, Some('p')) => Some(-1),
        (Some(NamedKey::PageDown), _) => Some(vis as isize),
        (Some(NamedKey::PageUp), _) => Some(-(vis as isize)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_and_scrolls() {
        assert_eq!(step(0, -1, 5, true), 4);
        assert_eq!(step(4, 1, 5, true), 0);
        assert_eq!(step(0, -1, 5, false), 0);
        assert_eq!(step(3, 10, 5, false), 4);
        let mut l = ListNav::default();
        l.step(6, 10, 4, false);
        assert_eq!(l, ListNav { sel: 6, top: 3 });
        l.step(-5, 10, 4, false);
        assert_eq!(l, ListNav { sel: 1, top: 1 });
        l.scroll(100, 10, 4);
        assert_eq!(l.top, 6);
        l.scroll(-100, 10, 4);
        assert_eq!(l.top, 0);
        l.show(2, 7, 4);
        assert_eq!(l.top, 4);
    }
}
