//! Tabs follow their terminal into another worktree (c11's "the folder is the truth", applied to
//! pmux's tree): when a pane's shell `cd`s, or its agent moves (`cd`, `EnterWorktree`), into
//! another worktree, of its own project or any other (or a workspace's own folder), its tab moves there. A pane split beside others moves
//! out into a tab of its own. A folder inside a sidebar folder that isn't in the sidebar yet is
//! added under that folder first: the git checkout holding the new directory, else (when the
//! sidebar folder is a workspace other than `~`'s own folder) the sidebar folder's direct child it is in.
use super::{App, Folder, Tab};
use crate::{config, git};
use crate::hold::Moved;
use std::path::{Path, PathBuf};

impl App {
    /// Pane `id` works in `dir` now.
    pub(super) fn follow_cwd(&mut self, id: u32, dir: &Path) {
        let Some(from) = self.panes.get(&id).filter(|p| p.is_term()).map(|p| p.view.clone()) else { return };
        self.adopt_repo(dir);
        let Some(to) = self.follow_target(&from, dir) else { return };
        self.move_pane(id, to);
    }

    /// When the deepest view holding `dir` is a folder's own (not a worktree) and `dir` is below
    /// it in a folder that isn't in the sidebar, add that folder under it (see `adopt_target`).
    fn adopt_repo(&mut self, dir: &Path) {
        let Some(view) = self
            .roots
            .iter()
            .flat_map(Folder::view_paths)
            .filter(|v| dir.starts_with(v))
            .max_by_key(|v| v.as_os_str().len())
        else {
            return;
        };
        let Some(folder) = self.folder_at(&view) else { return };
        // Plain folders are added only under a workspace: a top-level folder or one with children
        // already. A project's own subfolders (`ego/admin/app`) aren't projects.
        let workspace = !folder.children.is_empty() || self.roots.iter().any(|r| r.path == view);
        let home = std::fs::canonicalize(config::home()).unwrap_or_else(|_| config::home());
        let Some(add) = adopt_target(&view, dir, workspace && view != home) else { return };
        if self.folder_at(&add).is_some() {
            return;
        }
        match self.add_project(Some(&view), &add.display().to_string()) {
            Ok(name) => self.say(format!("added {name} to {}", self.names(&view).1)),
            Err(e) => self.say(e),
        }
    }

    /// The view `dir` is in (the deepest, when they nest), if it isn't `from`.
    fn follow_target(&self, from: &Path, dir: &Path) -> Option<PathBuf> {
        let views = self.roots.iter().flat_map(Folder::view_paths);
        let to = views.filter(|v| dir.starts_with(v)).max_by_key(|v| v.as_os_str().len())?;
        (to != from).then_some(to)
    }

    /// Move pane `id` to a new tab of view `to` (its whole tab, when it was alone in it). If it was
    /// the focused pane, the window goes along.
    fn move_pane(&mut self, id: u32, to: PathBuf) {
        let followed = self.focused() == Some(id);
        let Some(p) = self.panes.get_mut(&id) else { return };
        let from = std::mem::replace(&mut p.view, to.clone());
        if let Some(v) = self.views.get_mut(&from) {
            v.remove(id);
        }
        let v = self.views.entry(to.clone()).or_default();
        v.tabs.push(Tab { panes: vec![id], focus: 0 });
        if followed {
            v.tab = v.tabs.len() - 1;
        }
        let (ws, proj, wt) = self.names(&to);
        let env =
            vec![("PMUX_WORKSPACE".into(), ws), ("PMUX_PROJECT".into(), proj), ("PMUX_WORKTREE".into(), wt.clone())];
        if let Some(l) = &self.hold {
            l.moved(id, &Moved { view: to.clone(), env });
        }
        if followed {
            self.open_view(to);
        } else {
            self.say(format!("%{id} moved to {wt}"));
        }
        self.apply_layout();
        self.dirty = true;
    }
}

/// The folder to add under folder `view` for a terminal now in `dir` below it:
/// - the git checkout holding `dir`, when that is below `view` (for a linked worktree, its main
///   checkout, and only when that is below `view` too). Reads `.git` files only, no subprocess.
/// - otherwise, outside a repo and when `plain` (`view` is a workspace other than `~`, so
///   `cd ~/Downloads` or into a project's subfolder adds nothing), `view`'s direct child on the way
///   to `dir`, unless it is hidden.
fn adopt_target(view: &Path, dir: &Path, plain: bool) -> Option<PathBuf> {
    if dir == view || !dir.starts_with(view) {
        return None;
    }
    if let Some(common) = dir.ancestors().take_while(|a| *a != view).find_map(git::common_dir) {
        let main = common.parent().filter(|_| common.file_name() == Some(".git".as_ref()))?;
        return (main.starts_with(view) && main != view).then(|| main.to_path_buf());
    }
    if !plain {
        return None;
    }
    let child = dir.strip_prefix(view).ok()?.components().next()?;
    if child.as_os_str().to_string_lossy().starts_with('.') {
        return None;
    }
    Some(view.join(child))
}

#[cfg(test)]
mod tests {
    use super::adopt_target;
    use std::fs;

    #[test]
    fn adopts_plain_child_folders_only_when_allowed_and_not_hidden() {
        let root = std::env::temp_dir().join(format!("pmux-adopt-{}", std::process::id()));
        fs::create_dir_all(root.join("ws")).unwrap();
        let ws = fs::canonicalize(root.join("ws")).unwrap(); // macOS: /var is /private/var
        fs::create_dir_all(ws.join("plain/deep")).unwrap();
        fs::create_dir_all(ws.join(".hidden")).unwrap();
        fs::create_dir_all(ws.join("repo/sub")).unwrap();
        fs::create_dir_all(ws.join("repo/.git")).unwrap();
        fs::write(ws.join("repo/.git/HEAD"), "ref: refs/heads/main\n").unwrap();

        assert_eq!(adopt_target(&ws, &ws.join("plain"), true), Some(ws.join("plain")));
        assert_eq!(adopt_target(&ws, &ws.join("plain/deep"), true), Some(ws.join("plain")));
        assert_eq!(adopt_target(&ws, &ws.join(".hidden"), true), None);
        assert_eq!(adopt_target(&ws, &ws, true), None);
        assert_eq!(adopt_target(&ws, &ws.join("plain"), false), None, "not under home or a project");
        assert_eq!(adopt_target(&ws, &ws.join("repo/sub"), false), Some(ws.join("repo")), "repos always");
        fs::remove_dir_all(&root).unwrap();
    }
}
