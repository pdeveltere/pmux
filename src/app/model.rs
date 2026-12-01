//! Plain data: the workspace tree, sidebar rows, tabs, and UI interaction state.
use crate::{git, util};
use std::path::{Path, PathBuf};

/// A workspace: a folder of its own (its row opens a view there) holding a list of projects.
pub struct Workspace {
    pub name: String,
    pub path: PathBuf,
    pub projects: Vec<Project>,
}

impl Workspace {
    /// A workspace at `path`, named after its folder ("api 2" when `taken` has "api").
    pub fn new(path: PathBuf, projects: Vec<Project>, taken: &[Workspace]) -> Self {
        let base = util::file_name(&path);
        let free = |n: &String| !taken.iter().any(|w| &w.name == n);
        let name =
            (1..).map(|i| if i == 1 { base.clone() } else { format!("{base} {i}") }).find(free).expect("a free name");
        Workspace { name, path, projects }
    }

    /// Its own view plus every project's.
    pub fn view_paths(&self) -> Vec<PathBuf> {
        let mut v = vec![self.path.clone()];
        v.extend(self.projects.iter().flat_map(Project::view_paths));
        v
    }
}

pub struct Project {
    pub path: PathBuf,
    pub name: String,
    pub worktrees: Option<Vec<git::Worktree>>,
}

pub fn is_default_branch(b: &str) -> bool {
    b == "main" || b == "master"
}

impl Project {
    /// A project for directory `path` (canonicalized); `None` if it isn't one.
    pub fn open(path: &Path) -> Option<Self> {
        let path = std::fs::canonicalize(path).ok().filter(|p| p.is_dir())?;
        Some(Project { name: util::file_name(&path), worktrees: git::worktrees(&path), path })
    }
    pub fn branch(&self) -> Option<&str> {
        self.worktrees.as_ref()?.iter().find(|w| w.main).map(|w| w.branch.as_str())
    }
    /// Worktrees listed under the project: the linked ones. The main checkout is the project row
    /// itself, whatever branch it's on (the row names a branch other than the default).
    pub fn listed(&self) -> impl Iterator<Item = (usize, &git::Worktree)> {
        self.worktrees.iter().flatten().enumerate().filter(|(_, w)| !w.main)
    }
    /// The main checkout's branch when it isn't the default one, shown beside the project's name.
    pub fn off_branch(&self) -> Option<&str> {
        self.branch().filter(|b| !is_default_branch(b))
    }
    pub fn has_linked(&self) -> bool {
        self.listed().next().is_some()
    }
    /// The project's own view plus one per linked worktree.
    pub fn view_paths(&self) -> Vec<PathBuf> {
        let mut v = vec![self.path.clone()];
        v.extend(self.worktrees.iter().flatten().filter(|w| !w.main).map(|w| w.path.clone()));
        v
    }
}

/// Fold keys in `App::folded`.
pub fn ws_key(name: &str) -> String {
    format!("w:{name}")
}
pub fn proj_key(p: &Path) -> String {
    format!("p:{}", p.display())
}

/// A sidebar row: indices into workspaces / projects / worktrees.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Row {
    Ws(usize),
    Proj(usize, usize),
    Wt(usize, usize, usize),
    /// The name being typed for a new project (level 1) or worktree (level 2), as the first
    /// child of its parent: (workspace, level).
    New(usize, usize),
}

impl Row {
    /// The workspace this row belongs to.
    pub fn ws(self) -> usize {
        match self {
            Row::Ws(w) | Row::Proj(w, _) | Row::Wt(w, _, _) | Row::New(w, _) => w,
        }
    }
    /// Tree depth: workspace 0, project 1, worktree 2.
    pub fn level(self) -> usize {
        match self {
            Row::Ws(_) => 0,
            Row::Proj(..) => 1,
            Row::Wt(..) => 2,
            Row::New(_, lv) => lv,
        }
    }
}

/// End (exclusive) of the block of `rows[i]` and everything nested under it.
pub fn subtree_end(rows: &[Row], i: usize) -> usize {
    let lv = rows[i].level();
    rows[i + 1..].iter().position(|r| r.level() <= lv).map_or(rows.len(), |k| i + 1 + k)
}

/// One tab of a view: its panes, side by side.
#[derive(Default)]
pub struct Tab {
    pub panes: Vec<u32>,
    pub focus: usize,
}

/// A worktree's tabs.
#[derive(Default)]
pub struct View {
    pub tabs: Vec<Tab>,
    pub tab: usize,
}

impl View {
    pub fn cur(&self) -> Option<&Tab> {
        self.tabs.get(self.tab)
    }
    pub(super) fn cur_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.tab)
    }
    /// Show the tab holding `id` and focus it there.
    pub(super) fn reveal(&mut self, id: u32) {
        if let Some(t) = self.tabs.iter().position(|t| t.panes.contains(&id)) {
            self.tab = t;
            let tab = &mut self.tabs[t];
            tab.focus = tab.panes.iter().position(|x| *x == id).unwrap_or(0);
        }
    }
    /// Drop pane `id`; a tab whose last pane goes is removed too.
    pub(super) fn remove(&mut self, id: u32) {
        let Some(ti) = self.tabs.iter().position(|t| t.panes.contains(&id)) else { return };
        let t = &mut self.tabs[ti];
        t.panes.retain(|x| *x != id);
        t.focus = t.focus.min(t.panes.len().saturating_sub(1));
        if t.panes.is_empty() {
            self.tabs.remove(ti);
            if self.tab > ti || self.tab >= self.tabs.len() {
                self.tab = self.tab.saturating_sub(1);
            }
        }
    }
}

/// Something to remove from the sidebar. Named by identity (workspace name, project path), not
/// by position: a menu or y/n prompt can stay open while an agent's `pmux ws rm` / `project add`
/// shifts the lists, and must still act on what it was opened for (or on nothing).
#[derive(Clone)]
pub enum Close {
    Workspace(String),
    Project(PathBuf),
    /// (project path, worktree path, force): `git worktree remove`, deletes the checkout.
    Worktree(PathBuf, PathBuf),
}

/// A `git worktree remove` in flight: what it removes, and who waits for the answer.
pub struct Removal {
    pub proj: PathBuf,
    pub wt: PathBuf,
    /// Display name ("worktree feat-x").
    pub name: String,
    /// `--force`: also when it has uncommitted changes.
    pub force: bool,
    /// A `pmux worktree rm` caller waiting for the result.
    pub reply: Option<std::sync::mpsc::Sender<crate::api::Reply>>,
    /// Set when pmux deletes it by itself because it's merged: then the branch goes too.
    pub auto: Option<super::merged::Auto>,
}

/// A context-menu entry.
#[derive(Clone)]
pub enum Action {
    /// Add a project to this workspace (`None`: the selected one).
    AddProject(Option<String>),
    NewWorkspace,
    Toggle(String),
    NewWorktree(PathBuf),
    Open(PathBuf),
    CopyPath(PathBuf),
    Reveal(PathBuf),
    /// Copy text to the clipboard as-is.
    Copy(String),
    /// Open a file in an editor tab.
    OpenFile(PathBuf),
    /// New terminal tab with this cwd.
    Terminal(PathBuf),
    /// Expand/collapse an explorer folder.
    FileToggle(PathBuf),
    /// Move an explorer file or folder to the Trash.
    Trash(PathBuf),
    /// Rename an explorer file or folder in place.
    Rename(PathBuf),
    Delete(Close),
    Sep,
}

pub type MenuItem = (String, Action);

pub fn item(label: &str, a: Action) -> MenuItem {
    (label.into(), a)
}

pub fn sep() -> MenuItem {
    (String::new(), Action::Sep)
}

pub struct Menu {
    pub x: f32,
    pub y: f32,
    pub items: Vec<MenuItem>,
    pub hover: Option<usize>,
}

pub enum PromptKind {
    /// Add a project to the workspace with this name.
    AddProject(String),
    NewWorkspace,
    NewWorktree(PathBuf),
    /// Rename this explorer file or folder, typed over its row.
    Rename(PathBuf),
}

pub struct Prompt {
    pub kind: PromptKind,
    pub label: String,
    pub input: String,
    /// Caret, a byte offset into `input` on a char boundary.
    pub cursor: usize,
    /// Selection start; the selection runs between `anchor` and `cursor`.
    pub anchor: Option<usize>,
    /// Typed in a tree row (a new sidebar row, or the explorer row being renamed) instead of the status bar.
    pub inline: bool,
}

impl Prompt {
    pub(super) fn new(kind: PromptKind, label: impl Into<String>, input: &str) -> Self {
        Prompt { kind, label: label.into(), input: input.into(), cursor: input.len(), anchor: None, inline: false }
    }
    /// A name typed in a new sidebar row, like a new folder in Zed's project panel.
    pub(super) fn inline(kind: PromptKind) -> Self {
        Prompt { inline: true, ..Prompt::new(kind, "", "") }
    }
    /// Rename `path` in place: its name with the stem selected, like Zed and Finder.
    pub(super) fn rename(path: PathBuf, name: &str, dir: bool) -> Self {
        let stem = if dir { name.len() } else { name.rfind('.').filter(|&i| i > 0).unwrap_or(name.len()) };
        Prompt { cursor: stem, anchor: Some(0), inline: true, ..Prompt::new(PromptKind::Rename(path), "", name) }
    }

    /// The selected byte range, if any.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let a = self.anchor.filter(|&a| a != self.cursor)?;
        Some((a.min(self.cursor), a.max(self.cursor)))
    }

    /// Delete the selection; false when there is none.
    fn cut(&mut self) -> bool {
        let Some((a, b)) = self.selection() else {
            self.anchor = None;
            return false;
        };
        self.input.replace_range(a..b, "");
        self.cursor = a;
        self.anchor = None;
        true
    }

    pub fn insert(&mut self, s: &str) {
        self.cut();
        self.input.insert_str(self.cursor, s);
        self.cursor += s.len();
    }

    /// Backspace (`word`: ⌥, back to a word start; `all`: ⌘, to the line start).
    pub fn backspace(&mut self, word: bool, all: bool) {
        if self.cut() {
            return;
        }
        let to = if all {
            0
        } else if word {
            word_left(&self.input, self.cursor)
        } else {
            prev_char(&self.input, self.cursor)
        };
        self.input.replace_range(to..self.cursor, "");
        self.cursor = to;
    }

    pub fn delete(&mut self) {
        if self.cut() {
            return;
        }
        let to = next_char(&self.input, self.cursor);
        self.input.replace_range(self.cursor..to, "");
    }

    /// Move the caret (`extend`: ⇧, grow the selection). Without ⇧ a selection collapses to its edge.
    pub fn move_to(&mut self, to: usize, extend: bool) {
        if extend {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = to;
    }

    /// Caret target for ←/→ (`word`: ⌥, by word; `all`: ⌘, to an end), collapsing a selection first.
    pub fn step(&self, right: bool, word: bool, all: bool, extend: bool) -> usize {
        if let (Some((a, b)), false) = (self.selection(), extend) {
            return if right { b } else { a };
        }
        let (s, c) = (&self.input, self.cursor);
        match (right, word, all) {
            (true, _, true) => s.len(),
            (false, _, true) => 0,
            (true, true, _) => word_right(s, c),
            (false, true, _) => word_left(s, c),
            (true, false, _) => next_char(s, c),
            (false, false, _) => prev_char(s, c),
        }
    }

    pub fn set(&mut self, s: String) {
        self.cursor = s.len();
        self.anchor = None;
        self.input = s;
    }
}

fn prev_char(s: &str, i: usize) -> usize {
    s[..i].char_indices().next_back().map_or(0, |(j, _)| j)
}

fn next_char(s: &str, i: usize) -> usize {
    s[i..].chars().next().map_or(i, |c| i + c.len_utf8())
}

fn word_left(s: &str, i: usize) -> usize {
    let t = s[..i].trim_end_matches(|c: char| !c.is_alphanumeric());
    t.trim_end_matches(char::is_alphanumeric).len()
}

fn word_right(s: &str, i: usize) -> usize {
    let rest = &s[i..];
    let t = rest.trim_start_matches(|c: char| !c.is_alphanumeric());
    s.len() - t.trim_start_matches(char::is_alphanumeric).len()
}

/// Where a dragged sidebar row lands: insertion index before removal.
#[derive(Clone, Copy, PartialEq)]
pub enum Drop {
    Ws(usize),
    Proj(usize, usize),
}

/// A left-press on a workspace/project row: a click on release, or a reorder drag once it moves.
pub struct Drag {
    pub row: Row,
    pub(super) start_y: f32,
    pub active: bool,
    /// (target, row boundary the indicator line sits on, tree level of the line).
    pub target: Option<(Drop, usize, usize)>,
}

/// A part of the tab bar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TabHit {
    Tab(usize),
    /// The tab's × button.
    Close(usize),
    /// The + (new tab) button.
    New,
}

impl TabHit {
    /// The tab this is on (its body or its ×).
    pub fn tab(self) -> Option<usize> {
        match self {
            TabHit::Tab(i) | TabHit::Close(i) => Some(i),
            TabHit::New => None,
        }
    }
}

/// A resizable panel edge.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Edge {
    Sidebar,
    Files,
    /// The line between the workspace tree and the agents panel.
    Agents,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtree_and_view_remove() {
        let rows = [Row::Ws(0), Row::Proj(0, 0), Row::Wt(0, 0, 1), Row::Proj(0, 1), Row::Ws(1)];
        assert_eq!(subtree_end(&rows, 0), 4);
        assert_eq!(subtree_end(&rows, 1), 3);
        assert_eq!(subtree_end(&rows, 3), 4);
        assert_eq!(subtree_end(&rows, 4), 5);

        let mut v = View { tabs: vec![Tab { panes: vec![1], focus: 0 }, Tab { panes: vec![2, 3], focus: 1 }], tab: 1 };
        v.remove(3);
        assert_eq!((v.tab, v.tabs[1].focus), (1, 0));
        v.remove(1);
        assert_eq!((v.tabs.len(), v.tab), (1, 0));
        v.reveal(2);
        assert_eq!(v.cur().unwrap().panes, vec![2]);
    }

    #[test]
    fn rename_prompt_editing() {
        let mut p = Prompt::rename(PathBuf::from("/x/main.rs"), "main.rs", false);
        assert_eq!(p.selection(), Some((0, 4)), "stem selected");
        p.insert("lib");
        assert_eq!((p.input.as_str(), p.cursor), ("lib.rs", 3));
        p.move_to(p.step(true, false, false, false), false);
        p.backspace(false, false);
        assert_eq!(p.input, "librs");
        p.insert("é.");
        p.backspace(false, false);
        p.move_to(p.step(false, false, false, false), false);
        p.delete();
        assert_eq!(p.input, "librs");
        p.move_to(p.step(false, false, true, true), true);
        assert_eq!(p.selection(), Some((0, 3)));
        p.backspace(false, false);
        assert_eq!((p.input.as_str(), p.cursor), ("rs", 0));
        let mut d = Prompt::rename(PathBuf::from("/x/.github"), ".github", false);
        assert_eq!(d.selection(), Some((0, 7)), "a dotfile is all stem");
        d.move_to(d.input.len(), false);
        d.insert("-old two");
        d.backspace(true, false);
        assert_eq!(d.input, ".github-old ");
    }
}
