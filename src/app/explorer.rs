//! File explorer panel on the right: showing/hiding, keys, clicks, opening files.
use super::{item, sep, Action, App, Ev, Focus, MenuItem, Prompt, PromptKind};
use crate::files::Explorer;
use crate::{git, input, platform, util};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use winit::event::{KeyEvent, MouseButton};
use winit::keyboard::NamedKey;

const DOUBLE_CLICK: Duration = Duration::from_millis(400);

impl App {
    pub fn explorer(&self) -> Option<&Explorer> {
        self.files.get(self.current.as_ref()?)
    }

    pub(super) fn explorer_mut(&mut self) -> Option<&mut Explorer> {
        self.files.get_mut(self.current.as_ref()?)
    }

    /// ⌘⇧E: show and focus the explorer; when it already has focus, hide it.
    pub(super) fn toggle_files(&mut self) {
        if self.explorer().is_none() {
            return self.say("open a worktree to browse its files");
        }
        if self.show_files && self.focus == Focus::Files {
            return self.hide_files();
        }
        self.show_files_panel();
        self.focus = Focus::Files;
        let vis = self.files_visible_rows();
        if let Some(e) = self.explorer_mut() {
            e.reveal_sel(vis);
        }
    }

    /// Show the explorer, leaving the focus where it is.
    pub(super) fn show_files_panel(&mut self) {
        if self.explorer().is_none() {
            return self.say("open a worktree to browse its files");
        }
        if self.show_files {
            return;
        }
        self.show_files = true;
        if let Some(e) = self.explorer_mut() {
            e.rebuild();
        }
        self.files_rewatch();
        self.refresh_status();
    }

    pub(super) fn hide_files(&mut self) {
        self.show_files = false;
        self.files_hover = None;
        self.link_hover = None;
        if self.focus == Focus::Files {
            self.focus_default();
        }
        self.files_rewatch();
    }

    /// Watch the shown explorer's expanded folders (nothing while it's hidden).
    pub(super) fn files_rewatch(&self) {
        let dirs = self.explorer().filter(|_| self.show_files).map(Explorer::watch_dirs).unwrap_or_default();
        self.files_watcher.set(dirs);
    }

    /// Off the UI thread: `git status` for the shown explorer. At most one runs at a time.
    pub(super) fn refresh_status(&mut self) {
        let Some(root) = self.explorer().filter(|_| self.show_files).map(|e| e.root.clone()) else { return };
        if self.status_busy {
            self.status_again = true;
            return;
        }
        self.status_busy = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let st = git::status(&root);
            let _ = tx.send_event(Ev::FileStatus(root, st));
        });
    }

    /// Expand or collapse explorer row `i`.
    pub(super) fn files_toggle(&mut self, i: usize) {
        let vis = self.files_visible_rows();
        if let Some(e) = self.explorer_mut() {
            e.toggle(i);
            e.clamp_top(vis);
        }
        self.files_rewatch();
    }

    pub(super) fn files_scroll(&mut self, rows: i32) {
        let vis = self.files_visible_rows();
        if let Some(e) = self.explorer_mut() {
            e.top = e.top.saturating_add_signed(-rows as isize);
            e.clamp_top(vis);
        }
    }

    pub(super) fn files_click(&mut self, b: MouseButton, x: f32, y: f32) {
        let hit = self.files_row_at(y);
        self.focus = Focus::Files;
        if b == MouseButton::Right {
            return self.open_files_menu(hit, x, y);
        }
        let (Some(i), MouseButton::Left) = (hit, b) else { return };
        let now = Instant::now();
        let Some(e) = self.explorer_mut() else { return };
        let double = e.last_click.is_some_and(|(j, t)| j == i && now - t < DOUBLE_CLICK);
        e.last_click = Some((i, now));
        e.sel = i;
        if e.entries[i].dir {
            self.files_toggle(i);
        } else if double {
            let p = e.entries[i].path.clone();
            self.open_file(&p);
        }
    }

    pub(super) fn files_key(&mut self, k: &KeyEvent, ch: Option<char>) {
        let named = input::named(k);
        let is = |n: NamedKey, c: char| named == Some(n) || ch == Some(c);
        let vis = self.files_visible_rows();
        let Some(e) = self.explorer_mut() else { return };
        let n = e.entries.len();
        let i = e.sel.min(n - 1);
        let dir = e.entries[i].dir;
        let (mut toggled, mut open, mut leave, mut rename) = (false, None, false, false);
        let mut toggle = |e: &mut Explorer| {
            e.toggle(i);
            toggled = true;
        };
        if is(NamedKey::ArrowDown, 'j') {
            e.sel = (i + 1).min(n - 1);
        } else if is(NamedKey::ArrowUp, 'k') {
            e.sel = i.saturating_sub(1);
        } else if is(NamedKey::ArrowRight, 'l') && dir {
            // Right: expand, or step into an expanded folder. Left: collapse, or go to the parent.
            if e.is_open(i) {
                e.sel = (i + 1).min(n - 1);
            } else {
                toggle(e);
            }
        } else if is(NamedKey::ArrowLeft, 'h') {
            if e.is_open(i) {
                toggle(e);
            } else if let Some(p) = e.parent(i) {
                e.sel = p;
            }
        } else {
            match named {
                Some(NamedKey::PageDown) => e.sel = (i + vis).min(n - 1),
                Some(NamedKey::PageUp) => e.sel = i.saturating_sub(vis),
                Some(NamedKey::Home) => e.sel = 0,
                Some(NamedKey::End) => e.sel = n - 1,
                Some(NamedKey::Enter | NamedKey::Space) if dir => toggle(e),
                Some(NamedKey::Enter) => open = Some(e.entries[i].path.clone()),
                Some(NamedKey::Escape | NamedKey::Tab) => leave = true,
                Some(NamedKey::F2) => rename = i > 0,
                _ if ch == Some('r') => rename = i > 0,
                _ => {}
            }
        }
        e.reveal_sel(vis);
        if toggled {
            self.files_rewatch();
        }
        if let Some(p) = open {
            self.open_file(&p);
        }
        if leave {
            self.focus_default();
        }
        if rename {
            self.start_rename(i);
        }
    }

    /// The explorer row being renamed, if a rename is being typed.
    pub fn renaming(&self) -> Option<&Path> {
        match &self.prompt.as_ref()?.kind {
            PromptKind::Rename(p) => Some(p),
            _ => None,
        }
    }

    /// F2 / r / "Rename": type a new name over explorer row `i` (never the root).
    pub(super) fn start_rename(&mut self, i: usize) {
        let vis = self.files_visible_rows();
        let Some(e) = self.explorer_mut() else { return };
        let Some(en) = e.entries.get(i).filter(|_| i > 0) else { return };
        let p = Prompt::rename(en.path.clone(), &en.name, en.dir);
        e.sel = i;
        e.reveal_sel(vis);
        self.menu = None;
        self.prompt = Some(p);
        self.focus = Focus::Files;
        self.dirty = true;
    }

    /// Rename explorer file or folder `from` to `name` (in the same folder), keeping the tree's
    /// expanded folders, the selection, and editor tabs on the moved files.
    pub(super) fn rename_file(&mut self, from: &Path, name: &str) {
        if name == util::file_name(from) {
            return;
        }
        if name.contains('/') || name == "." || name == ".." {
            return self.say(format!("not a file name: {name}"));
        }
        let Some(parent) = from.parent() else { return };
        let to = parent.join(name);
        // A case-only change on a case-insensitive disk "exists" already: that's the same file.
        let same = std::fs::canonicalize(&to).ok() == std::fs::canonicalize(from).ok();
        if to.symlink_metadata().is_ok() && !same {
            return self.say(format!("{name} already exists"));
        }
        if let Err(err) = std::fs::rename(from, &to) {
            return self.say(format!("couldn't rename {}: {err}", util::file_name(from)));
        }
        let moved = |p: &Path| -> Option<PathBuf> { Some(to.join(p.strip_prefix(from).ok()?)) };
        for pane in self.panes.values_mut() {
            if let Some(ed) = pane.editor.as_mut() {
                if let Some(np) = moved(&ed.path) {
                    ed.path = np;
                }
            }
        }
        for r in &mut self.recent_files {
            if let Some(np) = moved(r) {
                *r = np;
            }
        }
        let vis = self.files_visible_rows();
        if let Some(e) = self.explorer_mut() {
            e.open = e.open.drain().map(|d| moved(&d).unwrap_or(d)).collect();
            e.rebuild();
            if let Some(i) = e.entries.iter().position(|en| en.path == to) {
                e.sel = i;
            }
            e.reveal_sel(vis);
        }
        self.editors_rewatch();
        self.files_rewatch();
        self.refresh_status();
    }

    fn open_files_menu(&mut self, row: Option<usize>, x: f32, y: f32) {
        let Some(i) = row else { return };
        let Some(e) = self.explorer_mut() else { return };
        e.sel = i;
        let en = &e.entries[i];
        let path = en.path.clone();
        let rel = path.strip_prefix(&e.root).map(|r| r.display().to_string()).unwrap_or_default();
        let mut items: Vec<MenuItem> = if en.dir {
            let label = if e.is_open(i) { "Collapse" } else { "Expand" };
            vec![
                item(label, Action::FileToggle(path.clone())),
                item("New terminal here", Action::Terminal(path.clone())),
            ]
        } else {
            let parent = path.parent().map_or_else(|| e.root.clone(), Path::to_path_buf);
            vec![
                item("Open", Action::OpenFile(path.clone())),
                item("Open in $EDITOR", Action::EditFile(path.clone())),
                item("New terminal here", Action::Terminal(parent)),
            ]
        };
        items.push(sep());
        items.push(item("Copy path", Action::CopyPath(path.clone())));
        if !rel.is_empty() {
            items.push(item("Copy relative path", Action::Copy(rel)));
        }
        items.push(item(platform::REVEAL_LABEL, Action::Reveal(path.clone())));
        if i > 0 {
            items.push(sep());
            items.push(item("Rename  F2", Action::Rename(path.clone())));
            items.push(item("Trash  ⌘⌫", Action::Trash(path)));
        }
        self.show_menu(items, x, y);
    }

    /// ⌘⌫ in the explorer: trash the selected row (never the root).
    pub(super) fn trash_selected(&mut self) {
        let Some(p) =
            self.explorer().and_then(|e| (e.sel > 0).then(|| e.entries.get(e.sel)).flatten()).map(|en| en.path.clone())
        else {
            return;
        };
        self.trash_file(&p);
    }

    /// Move `p` to the Trash and refresh the tree. The selection moves to the row that takes its place.
    pub(super) fn trash_file(&mut self, p: &Path) {
        if self.explorer().is_some_and(|e| e.root == p) {
            return self.say("can't trash the worktree root");
        }
        if let Err(err) = platform::trash(p) {
            return self.say(format!("couldn't trash {}: {err}", util::file_name(p)));
        }
        self.say(format!("moved {} to Trash", util::file_name(p)));
        let vis = self.files_visible_rows();
        if let Some(e) = self.explorer_mut() {
            let at = e.entries.iter().position(|en| en.path == p);
            e.open.retain(|d| !d.starts_with(p));
            e.rebuild();
            if let Some(i) = at {
                e.sel = i.min(e.entries.len() - 1);
            }
            e.reveal_sel(vis);
        }
        self.files_rewatch();
        self.refresh_status();
    }

    /// Open a file in `$EDITOR`, in a new terminal tab of the current view (the shell stays when the editor quits).
    pub(super) fn edit_in_terminal(&mut self, p: &Path) {
        let Some(view) = self.current.clone() else { return };
        let arg = p.strip_prefix(&view).ok().filter(|r| !r.as_os_str().is_empty()).unwrap_or(p);
        let cmd = format!("${{EDITOR:-vi}} {}\r", util::shell_quote(&arg.display().to_string()));
        if let Some(id) = self.spawn_here(None, true) {
            self.write_pane(id, cmd.as_bytes());
        }
    }
}
