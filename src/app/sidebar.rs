//! Sidebar: the folder tree (top-level folders are workspaces; git folders list their linked
//! worktrees), its keys, reordering, adding and closing.
use super::{
    flat_subtree_end, folder_key, parent_of, sibling_index, subtree_end, take, unique_name, App, Close, Drop, Ev,
    Focus, Folder, Panel, Prompt, PromptKind, Removal, Row,
};
use crate::api::Reply;
use crate::{config, git, input};
use std::path::{Path, PathBuf};
use winit::event::KeyEvent;
use winit::keyboard::NamedKey;

impl App {
    /// The visible sidebar rows, top to bottom.
    pub fn rows(&self) -> Vec<Row> {
        let mut out = Vec::new();
        // The row being typed in, if any: first under the folder it adds to.
        let inline = self.prompt.as_ref().filter(|p| p.inline).map(|p| &p.kind);
        // Rows deeper than this are inside a folded folder.
        let mut hide_below: Option<usize> = None;
        for (i, (d, f)) in self.flat().into_iter().enumerate() {
            match hide_below {
                Some(h) if d > h => continue,
                _ => hide_below = None,
            }
            out.push(Row::Folder(i, d));
            if matches!(inline, Some(PromptKind::AddProject(p) | PromptKind::NewWorktree(p)) if *p == f.path) {
                out.push(Row::New(i, d + 1));
            }
            if self.folded.contains(&folder_key(&f.path)) {
                hide_below = Some(d);
                continue;
            }
            out.extend(f.listed().map(|(t, _)| Row::Wt(i, t, d + 1)));
        }
        out
    }

    /// Folder `i` of `flat()`.
    pub(super) fn folder(&self, i: usize) -> Option<&Folder> {
        self.flat().get(i).map(|(_, f)| *f)
    }

    /// The folder at `path`, anywhere in the tree.
    pub(super) fn folder_at(&self, path: &Path) -> Option<&Folder> {
        self.folders().find(|f| f.path == path)
    }

    /// The view a row opens.
    pub fn row_view(&self, r: Row) -> Option<PathBuf> {
        match r {
            Row::Folder(i, _) => Some(self.folder(i)?.path.clone()),
            Row::Wt(i, t, _) => Some(self.folder(i)?.worktrees.as_ref()?.get(t)?.path.clone()),
            Row::New(..) => None,
        }
    }

    /// The fold key of a row that can fold.
    pub(super) fn fold_key(&self, row: Row) -> Option<String> {
        match row {
            Row::Folder(i, _) => self.folder(i).filter(|f| f.can_fold()).map(|f| folder_key(&f.path)),
            _ => None,
        }
    }

    fn row_valid(&self, row: Row) -> bool {
        match row {
            Row::Folder(..) => self.row_view(row).is_some(),
            Row::Wt(i, t, _) => {
                self.folder(i).and_then(|f| f.worktrees.as_ref()).is_some_and(|v| v.get(t).is_some_and(|w| !w.main))
            }
            Row::New(..) => false,
        }
    }

    fn select_row(&mut self, row: Row) {
        if let Some(i) = self.rows().iter().position(|r| *r == row) {
            self.sel = i;
        }
    }

    /// Select the row of the folder at `path`.
    fn select_folder(&mut self, path: &Path) {
        let rows = self.rows();
        let flat = self.flat();
        if let Some(i) = rows.iter().position(|r| matches!(r, Row::Folder(f, _) if flat[*f].1.path == path)) {
            self.sel = i;
        }
    }

    /// Top-level folder by name.
    pub(super) fn ws_index(&self, name: &str) -> Option<usize> {
        self.roots.iter().position(|w| w.name == name)
    }

    /// The selected row's folder.
    fn selected_folder(&self) -> Option<PathBuf> {
        let r = *self.rows().get(self.sel)?;
        Some(self.folder(r.folder())?.path.clone())
    }

    /// The top-level folder holding a view.
    pub(super) fn ws_of(&self, view: &Path) -> Option<usize> {
        self.roots.iter().position(|r| r.view_paths().iter().any(|v| v == view))
    }

    /// The deepest folder whose own folder holds `dir` (by path, not by tree position).
    pub(super) fn folder_containing(&self, dir: &Path) -> Option<&Folder> {
        self.folders().filter(|f| dir.starts_with(&f.path)).max_by_key(|f| f.path.as_os_str().len())
    }

    /// Click (or release without a drag): open the row's view.
    pub(super) fn click_row(&mut self, row: Row) {
        if let Some(v) = self.row_valid(row).then(|| self.row_view(row)).flatten() {
            self.open_view(v);
        }
    }

    pub(super) fn sidebar_key(&mut self, k: &KeyEvent, ch: Option<char>) {
        let rows = self.rows();
        if rows.is_empty() {
            match ch {
                Some('W' | 'a') => self.prompt_new_workspace(),
                Some('q') => self.quit = true,
                _ => {}
            }
            return;
        }
        self.sel = self.sel.min(rows.len() - 1);
        let row = rows[self.sel];
        let fold_key = self.fold_key(row);
        let folded = fold_key.as_ref().is_some_and(|f| self.folded.contains(f));
        let named = input::named(k);
        let is = |n: NamedKey, c: char| named == Some(n) || ch == Some(c);
        if is(NamedKey::ArrowDown, 'j') {
            self.sel = (self.sel + 1).min(rows.len() - 1);
        } else if is(NamedKey::ArrowUp, 'k') {
            self.sel = self.sel.saturating_sub(1);
        } else if is(NamedKey::ArrowRight, 'l') && folded {
            self.toggle_fold(fold_key.unwrap());
        } else if is(NamedKey::ArrowRight, 'l') || named == Some(NamedKey::Enter) {
            if let Some(v) = self.row_view(row) {
                self.open_view(v);
            }
        } else if is(NamedKey::ArrowLeft, 'h') {
            // ← folds, or goes to the parent row.
            match (row, fold_key) {
                (_, Some(f)) if !folded => self.toggle_fold(f),
                (Row::Folder(i, d), _) => {
                    if let Some(p) = parent_of(&self.flat(), i) {
                        self.select_row(Row::Folder(p, d - 1));
                    }
                }
                (Row::Wt(i, _, d), _) => self.select_row(Row::Folder(i, d - 1)),
                _ => {}
            }
        } else if matches!(named, Some(NamedKey::Escape | NamedKey::Tab)) {
            if self.focused().is_some() {
                self.focus = Focus::Panes;
            }
        } else {
            let git_folder = self.folder(row.folder()).filter(|f| f.worktrees.is_some()).map(|f| f.path.clone());
            match (ch, row) {
                (Some('a'), _) => self.prompt_add_project(self.folder(row.folder()).map(|f| f.path.clone())),
                (Some('W'), _) => self.prompt_new_workspace(),
                (Some('w'), Row::Folder(..) | Row::Wt(..)) if git_folder.is_some() => {
                    self.prompt_new_worktree(git_folder.unwrap());
                }
                (Some('w'), _) => self.say("not a git folder"),
                (Some('x'), Row::Wt(..)) => self.say("x closes a folder; right-click deletes a worktree"),
                (Some('x'), Row::Folder(i, _)) => {
                    if let Some(f) = self.folder(i) {
                        self.request_close(Close::Folder(f.path.clone()));
                    }
                }
                (Some('q'), _) => self.quit = true,
                _ => {}
            }
        }
    }

    // ---- reorder by drag ----

    /// Drop target for dragging folder row `row` with the mouse at screen y: (where it lands, row
    /// boundary the indicator line sits on, tree level of the line). A folder keeps its depth: it
    /// moves among the folders at its level, possibly under another parent.
    pub(super) fn drop_target(&self, row: Row, y: f32) -> Option<(Drop, usize, usize)> {
        let Row::Folder(_, depth) = row else { return None };
        let rows = self.rows();
        let n = rows.len();
        if n == 0 {
            return None;
        }
        let flat = self.flat();
        let pos = self.sidebar_tree(n).pos_at(y);
        let idx = (pos.floor().max(0.0) as usize).min(n - 1);
        let row_of = |f: usize| rows.iter().position(|r| *r == Row::Folder(f, flat[f].0));
        let hovered = match rows[idx] {
            Row::Folder(f, _) | Row::Wt(f, _, _) => f,
            Row::New(..) => return None,
        };
        // Over the row of a would-be parent: into it, first.
        if flat[hovered].0 + 1 == depth {
            let p = &flat[hovered].1.path;
            return Some((Drop { parent: Some(p.clone()), index: 0 }, row_of(hovered)? + 1, depth));
        }
        // Else beside the folder at the dragged one's depth that holds the hovered row.
        let mut at = hovered;
        while flat[at].0 > depth {
            at = parent_of(&flat, at)?;
        }
        if flat[at].0 != depth {
            return None;
        }
        let parent = parent_of(&flat, at).map(|p| flat[p].1.path.clone());
        let start = row_of(at)?;
        let end = subtree_end(&rows, start);
        let si = sibling_index(&flat, at);
        Some(if pos < (start + end) as f32 / 2.0 {
            (Drop { parent, index: si }, start, depth)
        } else {
            (Drop { parent, index: si + 1 }, end, depth)
        })
    }

    pub(super) fn drop_row(&mut self, row: Row, to: &Drop) {
        let Row::Folder(i, _) = row else { return };
        let Some(path) = self.folder(i).map(|f| f.path.clone()) else { return };
        // Not into itself or below it.
        if to.parent.as_ref().is_some_and(|p| self.is_under(p, &path)) {
            return;
        }
        if to.parent.as_ref().is_some_and(|p| self.folder_at(p).is_none()) {
            return self.say("that folder is no longer in the sidebar");
        }
        let Some((f, from_parent, from)) = take(&mut self.roots, &path) else { return };
        let index = if from_parent == to.parent && to.index > from { to.index - 1 } else { to.index };
        let list = self.children_mut(to.parent.as_deref()).expect("parent checked above");
        let index = index.min(list.len());
        list.insert(index, f);
        self.name_roots();
        self.select_folder(&path);
        self.save();
        self.dirty = true;
    }

    /// Whether the folder at `path` is `ancestor` or in its subtree.
    fn is_under(&self, path: &Path, ancestor: &Path) -> bool {
        let flat = self.flat();
        let Some(a) = flat.iter().position(|(_, f)| f.path == ancestor) else { return false };
        flat[a..flat_subtree_end(&flat, a)].iter().any(|(_, f)| f.path == path)
    }

    /// The children of the folder at `parent`, or the top-level list.
    fn children_mut(&mut self, parent: Option<&Path>) -> Option<&mut Vec<Folder>> {
        match parent {
            None => Some(&mut self.roots),
            Some(p) => super::find_mut(&mut self.roots, p).map(|f| &mut f.children),
        }
    }

    /// Top-level folders are named after their folder, unique among themselves; others just after
    /// their folder (a folder moved up or down the tree gets the right kind of name).
    fn name_roots(&mut self) {
        super::each_mut(&mut self.roots, &mut |f| f.name = crate::util::file_name(&f.path));
        for i in 0..self.roots.len() {
            let taken: Vec<&str> = self.roots[..i].iter().map(|f| f.name.as_str()).collect();
            let name = unique_name(&self.roots[i].name, &taken);
            self.roots[i].name = name;
        }
    }

    // ---- adding ----

    pub(super) fn prompt_new_workspace(&mut self) {
        self.prompt = Some(Prompt::new(PromptKind::NewWorkspace, "New workspace folder", "~/"));
    }

    /// The header's +: a top-level folder at `~`, opened right away (an existing one moves up).
    pub(super) fn add_home_workspace(&mut self) {
        let home = std::fs::canonicalize(config::home()).unwrap_or_else(|_| config::home());
        match self.roots.iter().position(|w| w.path == home) {
            Some(i) => {
                let ws = self.roots.remove(i);
                self.roots.insert(0, ws);
                self.name_roots();
                self.save();
                self.dirty = true;
            }
            None => {
                if let Err(e) = self.add_workspace(&home.display().to_string()) {
                    return self.say(e);
                }
            }
        }
        self.open_view(home);
    }

    /// Type the new worktree's branch in a new row under its folder.
    pub(super) fn prompt_new_worktree(&mut self, folder: PathBuf) {
        if self.folder_at(&folder).is_none() {
            return self.say("that folder is no longer in the sidebar");
        }
        self.unfold_to(&folder);
        self.start_inline(PromptKind::NewWorktree(folder));
    }

    /// Unfold the folder at `path` and every folder above it.
    fn unfold_to(&mut self, path: &Path) {
        let flat = self.flat();
        let mut at = flat.iter().position(|(_, f)| f.path == path);
        let mut keys = Vec::new();
        while let Some(i) = at {
            keys.push(folder_key(&flat[i].1.path));
            at = parent_of(&flat, i);
        }
        for k in keys {
            self.folded.remove(&k);
        }
    }

    /// Open an inline prompt: its row appears in the tree, selected (so it scrolls into view).
    fn start_inline(&mut self, kind: PromptKind) {
        if !self.show_sidebar {
            self.claim_dock(Panel::Sidebar);
            self.show_sidebar = true;
        }
        self.prompt = Some(Prompt::inline(kind));
        if let Some(i) = self.rows().iter().position(|r| matches!(r, Row::New(..))) {
            self.sel = i;
        }
        self.dirty = true;
    }

    /// An inline prompt `p` is done (taken out of `self.prompt`): select the row it was adding to.
    pub(super) fn end_inline(&mut self, p: &Prompt) {
        if !p.inline {
            return;
        }
        match &p.kind {
            PromptKind::AddProject(f) | PromptKind::NewWorktree(f) => self.select_folder(f),
            PromptKind::NewWorkspace => self.sel = self.sel.min(self.rows().len().saturating_sub(1)),
            PromptKind::Rename(_) => {}
        }
    }

    /// Add a folder under `parent` (default: the selected row's folder, else the last top-level one).
    pub(super) fn prompt_add_project(&mut self, parent: Option<PathBuf>) {
        let parent =
            match parent.or_else(|| self.selected_folder()).or_else(|| self.roots.last().map(|f| f.path.clone())) {
                Some(p) => p,
                None => {
                    // No folder yet: make one at ~ so the new one has a home.
                    match self.add_workspace("~") {
                        Ok(_) => self.roots[0].path.clone(),
                        Err(e) => return self.say(e),
                    }
                }
            };
        self.unfold_to(&parent);
        self.start_inline(PromptKind::AddProject(parent));
    }

    /// The inline new folder `name` under `parent`: a folder in `parent`'s (or an absolute / `~`
    /// path), made if it doesn't exist yet.
    pub(super) fn new_project(&mut self, parent: &Path, name: &str) -> Result<String, String> {
        let name = name.trim();
        let dir = if name.starts_with(['/', '~']) { config::expand(name) } else { parent.join(name) };
        if !dir.exists() {
            std::fs::create_dir_all(&dir).map_err(|e| format!("couldn't create {}: {e}", config::tilde(&dir)))?;
        }
        self.add_project(Some(parent), &dir.display().to_string())
    }

    /// Add folder `dir` at the top of the sidebar, as a workspace; its name.
    pub(super) fn add_workspace(&mut self, dir: &str) -> Result<String, String> {
        let name = self.insert_folder(None, 0, dir)?;
        self.select_row(Row::Folder(0, 0));
        Ok(name)
    }

    /// Add folder `dir` as the last child of `parent` (`None`: the last top-level folder); its name.
    pub(super) fn add_project(&mut self, parent: Option<&Path>, dir: &str) -> Result<String, String> {
        let at = self.children_mut(parent).map(|l| l.len()).ok_or("that folder is no longer in the sidebar")?;
        let name = self.insert_folder(parent, at, dir)?;
        if let Some(p) = parent {
            self.folded.remove(&folder_key(p));
        }
        let path = std::fs::canonicalize(config::expand(dir.trim())).unwrap_or_default();
        self.select_folder(&path);
        Ok(name)
    }

    /// Put folder `dir` at `index` among `parent`'s children; its name. Each folder is in the tree
    /// once.
    fn insert_folder(&mut self, parent: Option<&Path>, index: usize, dir: &str) -> Result<String, String> {
        let Some(f) = Folder::open(&config::expand(dir.trim())) else {
            return Err(format!("not a directory: {dir}"));
        };
        if let Some(have) = self.folder_at(&f.path) {
            return Err(format!("{} is already in the sidebar", have.name));
        }
        let path = f.path.clone();
        let list = self.children_mut(parent).ok_or("that folder is no longer in the sidebar")?;
        list.insert(index.min(list.len()), f);
        self.name_roots();
        self.save();
        self.rewatch();
        self.dirty = true;
        Ok(self.folder_at(&path).map(|f| f.name.clone()).unwrap_or_default())
    }

    /// Create a worktree for a new or existing branch, off the UI thread (a checkout of a big
    /// repo takes a while); `Ev::WorktreeAdded` opens it.
    pub(super) fn add_worktree(&mut self, project: &Path, branch: &str) {
        self.say(format!("creating worktree {branch}..."));
        let (tx, project, branch) = (self.tx.clone(), project.to_path_buf(), branch.to_string());
        std::thread::spawn(move || {
            let _ = tx.send_event(Ev::WorktreeAdded(git::add(&project, &branch)));
        });
    }

    pub(super) fn worktree_added(&mut self, r: Result<PathBuf, String>) {
        match r {
            Ok(dest) => {
                self.reload_git();
                self.open_view(dest);
            }
            Err(e) => self.say(e),
        }
    }

    // ---- closing (folders: sidebar only, files are never touched) ----

    /// (display name, views it covers, panes open in them); `None` when it's gone from the sidebar.
    pub(super) fn close_info(&self, c: &Close) -> Option<(String, Vec<PathBuf>, usize)> {
        let (name, paths) = match c {
            Close::Folder(path) => {
                let f = self.folder_at(path)?;
                (f.name.clone(), f.view_paths())
            }
            Close::Worktree(_, wt) => (format!("worktree {}", self.names(wt).2), vec![wt.clone()]),
        };
        let n = paths.iter().map(|v| self.panes_in(v).len()).sum();
        Some((name, paths, n))
    }

    /// Close right away, never asking: a folder only leaves the sidebar (its panes close, files
    /// stay); a worktree is removed with `--force`, uncommitted and untracked files and all.
    pub(super) fn request_close(&mut self, c: Close) {
        let Some((name, _, _)) = self.close_info(&c) else { return self.say("that's no longer in the sidebar") };
        match c {
            Close::Worktree(_, wt) if self.removing.contains(&wt) => self.say(format!("already deleting {name}")),
            Close::Worktree(proj, wt) => {
                self.start_removal(Removal { proj, wt, name, force: true, reply: None, auto: None });
            }
            c @ Close::Folder(_) => self.close(c),
        }
    }

    pub(super) fn close(&mut self, c: Close) {
        let Some((name, paths, _)) = self.close_info(&c) else { return self.say("that's no longer in the sidebar") };
        self.leave_views(&paths);
        match c {
            // Off the UI thread: removing a big checkout takes a while. The row stays until done.
            Close::Worktree(proj, wt) => {
                self.start_removal(Removal { proj, wt, name, force: true, reply: None, auto: None });
            }
            Close::Folder(path) => {
                if take(&mut self.roots, &path).is_some() {
                    self.folded.remove(&folder_key(&path));
                    self.name_roots();
                    self.closed_tree(format!("closed {name}"));
                }
            }
        }
        self.sel = self.sel.min(self.rows().len().saturating_sub(1));
        self.dirty = true;
    }

    /// Drop folders that were deleted or moved away on disk, like loading the config does: a
    /// nested one without children of its own. One with panes still open stays until they close,
    /// so no terminal is killed for it.
    pub fn prune_missing(&mut self) {
        let gone: Vec<PathBuf> = self
            .flat()
            .into_iter()
            .filter(|(d, f)| *d > 0 && f.children.is_empty() && !f.path.exists())
            .map(|(_, f)| f.path.clone())
            .filter(|p| self.close_info(&Close::Folder(p.clone())).is_some_and(|(_, _, panes)| panes == 0))
            .collect();
        if gone.is_empty() {
            return;
        }
        for p in &gone {
            if let Some(views) = self.folder_at(p).map(Folder::view_paths) {
                self.step_out(&views);
            }
            take(&mut self.roots, p);
            self.folded.remove(&folder_key(p));
        }
        self.name_roots();
        let names: Vec<String> = gone.iter().map(|p| crate::util::file_name(p)).collect();
        self.closed_tree(format!("removed {} (gone from disk)", names.join(", ")));
        self.sel = self.sel.min(self.rows().len().saturating_sub(1));
        self.dirty = true;
    }

    /// Kill the panes in `paths`, and step out if one of them is the current view.
    pub(super) fn leave_views(&mut self, paths: &[PathBuf]) {
        self.remember_views(paths);
        let ids: Vec<u32> = paths.iter().flat_map(|v| self.panes_in(v)).collect();
        self.kill_panes(ids);
        self.step_out(paths);
    }

    fn step_out(&mut self, paths: &[PathBuf]) {
        if self.current.as_ref().is_some_and(|cur| paths.contains(cur)) {
            self.current = None;
            self.focus = Focus::Sidebar;
            for v in paths {
                self.files.remove(v);
            }
            self.files_rewatch();
        }
    }

    /// Run `git worktree remove` off the UI thread; `Ev::WorktreeRemoved` reports back.
    pub(super) fn start_removal(&mut self, r: Removal) {
        self.say(format!("deleting {}...", r.name));
        self.removing.insert(r.wt.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let mut r = r;
            if r.auto.is_some() {
                git::drop_untracked_links(&r.wt);
            }
            let res = git::remove(&r.proj, &r.wt, r.force);
            if let (Ok(()), Some(a)) = (&res, r.auto.as_mut()) {
                a.branch_err = git::delete_branch(&r.proj, &a.branch, a.how.force_delete()).err();
            }
            let _ = tx.send_event(Ev::WorktreeRemoved(r, res));
        });
    }

    pub(super) fn worktree_removed(&mut self, r: Removal, res: Result<(), String>) {
        self.removing.remove(&r.wt);
        if let Some(auto) = &r.auto {
            if res.is_ok() {
                self.leave_views(std::slice::from_ref(&r.wt));
            }
            self.merged_removed(&r.wt, &r.name, auto, &res);
            self.reload_git();
            self.sel = self.sel.min(self.rows().len().saturating_sub(1));
            self.dirty = true;
            return;
        }
        let answer = match res {
            Ok(()) => {
                // Its terminals ran in a folder that's gone now.
                self.leave_views(std::slice::from_ref(&r.wt));
                self.say(format!("deleted {}", r.name));
                Reply::ok(format!("deleted {}", config::tilde(&r.wt)))
            }
            Err(e) => {
                let m = format!("couldn't delete {}: {e}", r.name);
                self.say(m.clone());
                Reply::err(m)
            }
        };
        if let Some(tx) = r.reply {
            let _ = tx.send(answer);
        }
        self.reload_git();
        self.sel = self.sel.min(self.rows().len().saturating_sub(1));
        self.dirty = true;
    }

    /// After removing a folder from the tree.
    fn closed_tree(&mut self, msg: String) {
        self.save();
        self.rewatch();
        self.say(msg);
    }
}
