//! Keyboard: app shortcuts (⌘ and the C-a prefix), prompts, and routing keys to the focused part.
use super::bindings::{chords_of, Chord, Cmd};
use super::{App, Focus, Panel, Prompt, PromptKind};
use crate::{config, input, platform};
use alacritty_terminal::term::TermMode;
use winit::event::{ElementState, KeyEvent};
use winit::keyboard::{ModifiersState, NamedKey};

impl App {
    pub fn on_paste(&mut self, s: &str) {
        if self.finder.is_some() {
            return self.finder_paste(s);
        }
        if let Some(p) = &mut self.prompt {
            return p.insert(s.trim());
        }
        if self.git_paste(s) {
            return;
        }
        if self.has_focused_editor() {
            return self.editor_paste(s);
        }
        if let Some(id) = self.focused_search() {
            return self.search_paste(id, s);
        }
        if let Some(id) = self.focused_settings() {
            return self.settings_paste(id, s);
        }
        if let Some(id) = self.focused_term_find() {
            return self.term_find_paste(id, s);
        }
        let Some(id) = self.focused().filter(|_| self.focus == Focus::Panes) else { return };
        let bp = self.panes[&id].vt.mode().contains(TermMode::BRACKETED_PASTE);
        let s = s.replace("\r\n", "\r").replace('\n', "\r");
        let data = if bp { format!("\x1b[200~{s}\x1b[201~") } else { s };
        self.type_pane(id, data.as_bytes());
    }

    pub fn on_key(&mut self, k: &KeyEvent) {
        if k.state != ElementState::Pressed {
            return;
        }
        self.dirty = true;
        let m = self.mods;
        let ch = input::char(k);
        if self.menu.is_some() {
            return self.menu_key(k);
        }
        if self.finder.is_some() {
            return self.finder_key(k, ch);
        }
        // App shortcuts on Cmd (Super).
        if m.super_key()
            && self.focus == Focus::Files
            && self.prompt.is_none()
            && input::named(k) == Some(NamedKey::Backspace)
        {
            return self.trash_selected();
        }
        // ⌘ editing keys in a prompt: ⌘⌫, ⌘←/→, ⌘A/C/X/V. Other ⌘ shortcuts still work.
        if m.super_key()
            && self.prompt.is_some()
            && (input::named(k).is_some_and(|n| n != NamedKey::Escape && n != NamedKey::Tab)
                || matches!(ch_lower(k), Some('a' | 'c' | 'x' | 'v')))
        {
            return self.prompt_key(k);
        }
        if m.super_key() {
            if self.prompt.is_none()
                && (self.editor_cmd_key(k, ch)
                    || self.search_cmd_key(k)
                    || self.settings_cmd_key(k)
                    || self.git_cmd_key(k)
                    || self.term_find_cmd_key(ch))
            {
                return;
            }
            if let Some(c) = self.bindings.key(&chords_of(k, m)) {
                self.run(c, k);
            }
            return;
        }
        if self.prompt.is_some() {
            return self.prompt_key(k);
        }
        // The commit message takes every key, the prefix's included.
        if self.focus == Focus::Git && self.git.typing && self.git_shown() {
            return self.git_key(k);
        }
        let chords = chords_of(k, m);
        if self.prefix {
            // A modifier on its own doesn't end the prefix (Shift, for `|`).
            let modifier =
                matches!(input::named(k), Some(NamedKey::Shift | NamedKey::Control | NamedKey::Alt | NamedKey::Super));
            if chords.is_empty() || modifier {
                return;
            }
            self.prefix = false;
            return self.prefix_key(k, &chords);
        }
        if self.bindings.is_prefix(&chords) {
            self.prefix = true;
            return;
        }
        // Shortcuts without ⌘ (ctrl-tab, or the user's own).
        if let Some(c) = self.bindings.key(&chords) {
            return self.run(c, k);
        }
        if self.focus == Focus::Files && self.explorer().is_some() {
            return self.files_key(k, ch);
        }
        if self.focus == Focus::Git && self.git_shown() {
            return self.git_key(k);
        }
        let id = match self.focused() {
            Some(id) if self.focus != Focus::Sidebar => id,
            _ => return self.sidebar_key(k, ch),
        };
        if self.panes[&id].editor.is_some() {
            return self.editor_key(k);
        }
        if self.panes[&id].search.is_some() {
            return self.search_tab_key(id, k);
        }
        if self.panes[&id].diff.is_some() {
            return self.diff_tab_key(id, k);
        }
        if self.panes[&id].settings.is_some() {
            return self.settings_tab_key(id, k);
        }
        if self.panes[&id].find.is_some() {
            return self.term_find_key(id, k);
        }
        let mode = self.panes[&id].vt.mode();
        let kitty = mode.intersects(TermMode::KITTY_KEYBOARD_PROTOCOL);
        let bytes = input::encode(k, m, mode.contains(TermMode::APP_CURSOR), kitty);
        if !bytes.is_empty() {
            self.type_pane(id, &bytes);
        }
    }

    /// Run a shortcut's command. `k` is the key that ran it (for `send_prefix`).
    fn run(&mut self, c: Cmd, k: &KeyEvent) {
        match c {
            Cmd::Clear => self.clear_focused(),
            Cmd::Copy => {
                if let Some(s) = self.term_selection_text() {
                    platform::clipboard_set(&s);
                }
            }
            Cmd::Paste => {
                if let Some(s) = platform::clipboard_get() {
                    self.on_paste(&s);
                }
            }
            Cmd::GoToFile => self.open_finder(),
            Cmd::Settings => self.open_settings(),
            Cmd::FindInProject => self.open_project_search(),
            Cmd::Split => self.split(),
            Cmd::NewTab => self.new_tab(),
            Cmd::ReopenTab => self.reopen_closed(),
            Cmd::PrevTab => self.select_tab(-1, true),
            Cmd::NextTab => self.select_tab(1, true),
            Cmd::Tab(i) => self.select_tab(isize::from(i), false),
            Cmd::Close => self.close_focused(),
            Cmd::FocusPrev => self.move_focus(-1),
            Cmd::FocusNext => self.move_focus(1),
            Cmd::ToggleSidebar => self.toggle_panel(Panel::Sidebar),
            Cmd::ToggleAgents => self.toggle_panel(Panel::Agents),
            Cmd::ToggleJobs => self.toggle_panel(Panel::Jobs),
            Cmd::ToggleFiles => self.toggle_files(),
            Cmd::ToggleGit => self.toggle_git(),
            Cmd::Changes => self.open_diff(None, true),
            Cmd::FocusSidebar => self.toggle_sidebar_focus(),
            Cmd::NextAttention => self.next_attention(),
            Cmd::Quit => self.quit = true,
            Cmd::FontBigger => self.zoom = Some(1),
            Cmd::FontSmaller => self.zoom = Some(-1),
            Cmd::FontReset => self.zoom = Some(0),
            Cmd::NextWorktree => self.step_view(1),
            Cmd::PrevWorktree => self.step_view(-1),
            Cmd::SendPrefix => {
                if let Some(id) = self.focused() {
                    let mode = self.panes[&id].vt.mode();
                    let kitty = mode.intersects(TermMode::KITTY_KEYBOARD_PROTOCOL);
                    let bytes = input::encode(k, self.mods, mode.contains(TermMode::APP_CURSOR), kitty);
                    self.type_pane(id, &bytes);
                }
            }
            Cmd::None => {}
        }
    }

    /// The key after the prefix (tmux style). The prefix again types the prefix key itself.
    fn prefix_key(&mut self, k: &KeyEvent, chords: &[Chord]) {
        let c = if self.bindings.is_prefix(chords) { Some(Cmd::SendPrefix) } else { self.bindings.prefix_key(chords) };
        if let Some(c) = c {
            self.run(c, k);
        }
    }

    fn prompt_key(&mut self, k: &KeyEvent) {
        let Some(mut p) = self.prompt.take() else { return };
        let m = self.mods;
        match input::named(k) {
            Some(NamedKey::Escape) => return self.end_inline(&p),
            Some(NamedKey::Enter) => {
                self.end_inline(&p);
                return self.submit(p);
            }
            Some(NamedKey::Backspace) => p.backspace(m.alt_key(), m.super_key() || m.control_key()),
            Some(NamedKey::Delete) => p.delete(),
            Some(n @ (NamedKey::ArrowLeft | NamedKey::ArrowRight)) => {
                let to = p.step(n == NamedKey::ArrowRight, m.alt_key(), m.super_key(), m.shift_key());
                p.move_to(to, m.shift_key());
            }
            Some(n @ (NamedKey::Home | NamedKey::End | NamedKey::ArrowUp | NamedKey::ArrowDown)) => {
                let end = matches!(n, NamedKey::End | NamedKey::ArrowDown);
                p.move_to(if end { p.input.len() } else { 0 }, m.shift_key());
            }
            Some(NamedKey::Tab) => {
                match &p.kind {
                    // A new folder's name is relative to its parent folder.
                    PromptKind::AddProject(parent) if !p.input.starts_with(['/', '~']) => {
                        let root = format!("{}/", parent.display().to_string().trim_end_matches('/'));
                        let done = complete_dir(&format!("{root}{}", p.input));
                        p.set(done.strip_prefix(&root).map_or_else(|| p.input.clone(), str::to_string));
                    }
                    PromptKind::AddProject(_) | PromptKind::NewWorkspace => p.set(complete_dir(&p.input)),
                    PromptKind::NewWorktree(_) | PromptKind::Rename(_) => {}
                }
            }
            _ if m.super_key() => match ch_lower(k) {
                Some('a') => {
                    p.anchor = Some(0);
                    p.cursor = p.input.len();
                }
                Some('c' | 'x') => {
                    if let Some((a, b)) = p.selection() {
                        platform::clipboard_set(&p.input[a..b]);
                        if ch_lower(k) == Some('x') {
                            p.backspace(false, false);
                        }
                    }
                }
                Some('v') => {
                    if let Some(s) = platform::clipboard_get() {
                        p.insert(s.trim());
                    }
                }
                _ => {}
            },
            _ if m.control_key() => match ch_lower(k) {
                Some('a') => p.move_to(0, false),
                Some('e') => p.move_to(p.input.len(), false),
                _ => {}
            },
            _ => {
                if let Some(t) = &k.text {
                    let t: String = t.chars().filter(|c| !c.is_control()).collect();
                    if !t.is_empty() {
                        p.insert(&t);
                    }
                }
            }
        }
        self.prompt = Some(p);
    }

    fn submit(&mut self, p: Prompt) {
        let input = p.input.trim();
        if input.is_empty() {
            return;
        }
        let r = match p.kind {
            // By path: the folder may have moved (or gone) while the prompt was open.
            PromptKind::AddProject(parent) => match self.folder_at(&parent) {
                Some(_) => self.new_project(&parent, input).map(|name| format!("added {name}")),
                None => Err("that folder is no longer in the sidebar".into()),
            },
            PromptKind::NewWorkspace => self.add_workspace(input).map(|name| format!("added workspace {name}")),
            PromptKind::NewWorktree(proj) => return self.add_worktree(&proj, input),
            PromptKind::Rename(path) => return self.rename_file(&path, input),
        };
        match r {
            Ok(m) if m.is_empty() => {}
            Ok(m) | Err(m) => self.say(m),
        }
    }
}

/// The key's character without modifiers, lowercased (for ⌘/⌃ shortcuts).
fn ch_lower(k: &KeyEvent) -> Option<char> {
    input::base_char(k, ModifiersState::empty()).map(|c| c.to_ascii_lowercase())
}

/// Tab completion of a directory path: extend to the longest common prefix of matching folders.
fn complete_dir(input: &str) -> String {
    // Split the input itself at its last `/`: the name being completed is the text after it.
    // (Splitting the expanded path instead breaks on `~`, `.` and `..`, whose expansions differ
    // in length from what was typed.)
    if input == "~" {
        return "~/".into();
    }
    let (base, pre) = match input.rfind('/') {
        Some(i) => (&input[..=i], &input[i + 1..]),
        None => ("", input),
    };
    if pre == "." || pre == ".." {
        return format!("{input}/");
    }
    let dir = if base.is_empty() { std::path::PathBuf::from(".") } else { config::expand(base) };
    let Ok(rd) = std::fs::read_dir(&dir) else { return input.into() };
    let m: Vec<String> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(pre) && (!n.starts_with('.') || pre.starts_with('.')))
        .collect();
    let Some(first) = m.first() else { return input.into() };
    let mut common = first.clone();
    for n in &m[1..] {
        while !n.starts_with(&common) {
            common.pop();
        }
    }
    format!("{base}{common}{}", if m.len() == 1 { "/" } else { "" })
}

#[cfg(test)]
mod tests {
    use super::complete_dir;

    #[test]
    fn complete_dir_never_panics_on_short_or_special_input() {
        assert_eq!(complete_dir("~"), "~/");
        assert_eq!(complete_dir(".."), "../");
        assert_eq!(complete_dir("~/."), "~/./");
        let _ = complete_dir("");
        let _ = complete_dir("/");
        let _ = complete_dir("x/.");
        let root = env!("CARGO_MANIFEST_DIR");
        assert_eq!(complete_dir(&format!("{root}/sr")), format!("{root}/src/"));
    }
}
