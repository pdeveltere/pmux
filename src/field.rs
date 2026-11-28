//! One-line text fields (the ⌘P query, find bars, search and settings queries, prompts): the
//! editing keys they all share, so each field behaves the same.
use crate::input;
use winit::event::KeyEvent;
use winit::keyboard::{ModifiersState, NamedKey};

/// What a key did to a field.
#[derive(Debug, PartialEq, Eq)]
pub enum Edit {
    /// The text changed.
    Changed,
    /// Taken, text unchanged (⌘C, or ⌫ on an empty field).
    Kept,
    /// Not a field key: the caller's to handle (Enter, arrows, ⌃ and ⌘ shortcuts, …).
    Unhandled,
}

/// Apply key `k` to `text`: typed text; ⌫ deletes a character, ⌥⌫ a word, ⌘⌫ everything; ⌘C
/// copies the text. Callers handle their own keys first.
pub fn key(text: &mut String, k: &KeyEvent, m: ModifiersState) -> Edit {
    let before = text.len();
    if input::named(k) == Some(NamedKey::Backspace) {
        if m.super_key() {
            text.clear();
        } else if m.alt_key() {
            delete_word(text);
        } else {
            text.pop();
        }
    } else if m.super_key() {
        if m.alt_key() || input::base_char(k, ModifiersState::empty()) != Some('c') {
            return Edit::Unhandled;
        }
        crate::platform::clipboard_set(text);
        return Edit::Kept;
    } else if m.control_key() || !k.text.as_deref().is_some_and(|t| type_str(text, t)) {
        return Edit::Unhandled;
    }
    if text.len() == before {
        Edit::Kept
    } else {
        Edit::Changed
    }
}

/// Paste `s` into `text`: its first line, without control characters. True if anything was added.
pub fn paste(text: &mut String, s: &str) -> bool {
    type_str(text, s.lines().next().unwrap_or(""))
}

/// Append `t` minus control characters; true if anything was added.
fn type_str(text: &mut String, t: &str) -> bool {
    let before = text.len();
    text.extend(t.chars().filter(|c| !c.is_control()));
    text.len() != before
}

/// ⌥⌫: drop trailing non-word characters, then the word before them (letters, digits, `_`).
fn delete_word(s: &mut String) {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let end = s.trim_end_matches(|c: char| !word(c)).len();
    s.truncate(s[..end].trim_end_matches(word).len());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_and_paste() {
        let mut s = String::from("foo bar_baz.. ");
        delete_word(&mut s);
        assert_eq!(s, "foo ");
        delete_word(&mut s);
        assert_eq!(s, "");
        delete_word(&mut s);
        assert_eq!(s, "");
        let mut s = String::from("a");
        assert!(paste(&mut s, "b\tc\nd"));
        assert_eq!(s, "abc");
        assert!(!paste(&mut s, "\n"));
    }
}
