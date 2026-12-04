//! Right-click context menus and the actions their items run.
use super::{folder_key, item, sep, Action, App, Close, Menu, MenuItem, Row};
use crate::{config, platform};
use winit::event::KeyEvent;
use winit::keyboard::NamedKey;

impl App {
    /// Context menu for sidebar row `row` (or the empty area below the rows).
    pub(super) fn open_sidebar_menu(&mut self, row: Option<usize>, x: f32, y: f32) {
        let rows = self.rows();
        let fold = |app: &Self, key: String| {
            item(if app.folded.contains(&key) { "Expand" } else { "Collapse" }, Action::Toggle(key))
        };
        let items: Vec<MenuItem> = match row.and_then(|i| rows.get(i).copied()) {
            Some(Row::Folder(i, _)) => {
                let Some(f) = self.folder(i) else { return };
                let mut v = vec![item("New folder…", Action::AddProject(Some(f.path.clone())))];
                if f.worktrees.is_some() {
                    v.push(item("New worktree…", Action::NewWorktree(f.path.clone())));
                }
                if f.can_fold() {
                    v.push(fold(self, folder_key(&f.path)));
                }
                v.push(item("New job here…", Action::NewJob(f.path.clone())));
                v.extend(path_items(&f.path));
                v.extend([sep(), item("Close", Action::Delete(Close::Folder(f.path.clone())))]);
                v
            }
            Some(Row::Wt(i, t, _)) => {
                let Some(pr) = self.folder(i) else { return };
                let Some(wt) = pr.worktrees.as_ref().and_then(|w| w.get(t)) else { return };
                let mut v = vec![
                    item("Open", Action::Open(wt.path.clone())),
                    item("New job here…", Action::NewJob(wt.path.clone())),
                ];
                v.extend(path_items(&wt.path));
                // Not while it's already being deleted: the row says "deleting…".
                if !self.removing.contains(&wt.path) {
                    v.extend([
                        sep(),
                        item("Delete worktree", Action::Delete(Close::Worktree(pr.path.clone(), wt.path.clone()))),
                    ]);
                }
                v
            }
            Some(Row::New(..)) => return,
            None => vec![item("New workspace…", Action::NewWorkspace), item("Add folder…", Action::AddProject(None))],
        };
        if let Some(i) = row {
            self.sel = i;
        }
        self.show_menu(items, x, y);
    }

    /// Open a menu at (x, y), kept inside the window.
    /// Right-click on a panel's status bar button: move it to the other dock, as in Zed. The menu
    /// opens above the button.
    pub(super) fn dock_menu(&mut self, p: super::Panel, b: super::R) {
        let s = self.side_of(p).other();
        let label = match s {
            super::Side::Left => "Dock Left",
            super::Side::Right => "Dock Right",
        };
        let items = vec![item(label, Action::Dock(p, s))];
        let (_, h) = self.menu_size(&items);
        self.show_menu(items, b.x, b.y - h);
    }

    pub(super) fn show_menu(&mut self, items: Vec<MenuItem>, x: f32, y: f32) {
        let (w, h) = self.menu_size(&items);
        let x = x.min(self.w - w - self.px(4.0)).max(0.0);
        let y = y.min(self.h - h - self.px(4.0)).max(0.0);
        self.menu = Some(Menu { x, y, items, hover: None });
        self.dirty = true;
    }

    pub(super) fn menu_key(&mut self, k: &KeyEvent) {
        let Some(m) = self.menu.as_mut() else { return };
        let n = m.items.len();
        // Next non-separator item in direction `d`, wrapping.
        let step = |from: Option<usize>, d: isize| -> Option<usize> {
            let mut i = from.map_or(if d > 0 { -1 } else { n as isize }, |i| i as isize);
            for _ in 0..n {
                i = (i + d).rem_euclid(n as isize);
                if !matches!(m.items[i as usize].1, Action::Sep) {
                    return Some(i as usize);
                }
            }
            None
        };
        match crate::input::named(k) {
            Some(NamedKey::ArrowDown) => m.hover = step(m.hover, 1),
            Some(NamedKey::ArrowUp) => m.hover = step(m.hover, -1),
            Some(NamedKey::Enter) => {
                if let Some(i) = m.hover {
                    let a = m.items[i].1.clone();
                    self.menu = None;
                    self.run_action(a);
                }
            }
            Some(NamedKey::Escape) => self.menu = None,
            _ => {}
        }
    }

    pub(super) fn run_action(&mut self, a: Action) {
        self.dirty = true;
        match a {
            Action::AddProject(None) => self.prompt_add_project(None),
            Action::AddProject(Some(p)) => match self.folder_at(&p) {
                Some(_) => self.prompt_add_project(Some(p)),
                None => self.say("that folder is no longer in the sidebar"),
            },
            Action::NewWorkspace => self.prompt_new_workspace(),
            Action::Toggle(key) => self.toggle_fold(key),
            Action::NewWorktree(p) => self.prompt_new_worktree(p),
            Action::Open(v) => self.open_view(v),
            Action::CopyPath(p) => {
                platform::clipboard_set(&p.display().to_string());
                self.say(format!("copied {}", config::tilde(&p)));
            }
            Action::Reveal(p) => platform::reveal(&p),
            Action::Copy(t) => {
                platform::clipboard_set(&t);
                self.say(format!("copied {t}"));
            }
            Action::OpenFile(p) => self.open_file(&p),
            Action::Terminal(d) => {
                self.spawn_here(Some(&d), true);
            }
            Action::FileToggle(p) => {
                if let Some(i) = self.explorer().and_then(|e| e.entries.iter().position(|en| en.path == p)) {
                    self.files_toggle(i);
                }
            }
            Action::Trash(p) => self.trash_file(&p),
            Action::Rename(p) => {
                if let Some(i) = self.explorer().and_then(|e| e.entries.iter().position(|en| en.path == p)) {
                    self.start_rename(i);
                }
            }
            Action::Delete(c) => self.request_close(c),
            Action::RunJob(name) => self.run_job(&name),
            Action::EnableJob(name, on) => self.enable_job(&name, on),
            Action::ShowPane(id) => self.show_pane(id),
            Action::EditJob(f) => self.open_jobs_file(&f),
            Action::DeleteJob(name) => self.delete_job(&name),
            Action::ShowRun(i, k) => self.show_run(i, k),
            Action::OpenResults(i, k) => self.open_results(i, k),
            Action::DeleteRun(i, k) => self.delete_run(i, k),
            Action::NewJob(d) => self.new_job(&d),
            Action::Git(a) => self.git_action(a),
            Action::Dock(p, s) => {
                self.dock[p.idx()] = s;
                if self.panel_shown(p) {
                    self.claim_dock(p);
                }
                self.status_hover = None;
            }
            Action::Sep => {}
        }
    }
}

/// "Copy path" / "Reveal" items for a folder, after a separator.
fn path_items(p: &std::path::Path) -> [MenuItem; 3] {
    [
        sep(),
        item("Copy path", Action::CopyPath(p.to_path_buf())),
        item(platform::REVEAL_LABEL, Action::Reveal(p.to_path_buf())),
    ]
}
