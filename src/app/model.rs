//! Plain data: the workspace tree, sidebar rows, tabs, and UI interaction state.
use crate::{git, util};
use std::path::{Path, PathBuf};

/// A sidebar folder: it opens a view of its own, lists its linked worktrees when it's a git
/// checkout, and holds child folders. Top-level folders are what the sidebar calls workspaces.
pub struct Folder {
    pub path: PathBuf,
    /// The folder's name; top-level ones are unique ("api 2" when "api" is taken).
    pub name: String,
    /// `None` when it isn't a git checkout root.
    pub worktrees: Option<Vec<git::Worktree>>,
    pub children: Vec<Folder>,
}

pub fn is_default_branch(b: &str) -> bool {
    b == "main" || b == "master"
}

impl Folder {
    /// A folder for directory `path` (canonicalized), without children; `None` if it isn't one.
    pub fn open(path: &Path) -> Option<Self> {
        let path = std::fs::canonicalize(path).ok().filter(|p| p.is_dir())?;
        Some(Folder { name: util::file_name(&path), worktrees: git::worktrees(&path), path, children: vec![] })
    }
    /// A folder that's gone from disk, kept so its children (and the config) aren't lost.
    pub fn missing(path: PathBuf) -> Self {
        Folder { name: util::file_name(&path), worktrees: None, path, children: vec![] }
    }
    pub fn branch(&self) -> Option<&str> {
        self.worktrees.as_ref()?.iter().find(|w| w.main).map(|w| w.branch.as_str())
    }
    /// Worktrees listed under the folder: the linked ones. The main checkout is the folder row
    /// itself, whatever branch it's on (the row names a branch other than the default).
    pub fn listed(&self) -> impl Iterator<Item = (usize, &git::Worktree)> {
        self.worktrees.iter().flatten().enumerate().filter(|(_, w)| !w.main)
    }
    /// The main checkout's branch when it isn't the default one, shown beside the folder's name.
    pub fn off_branch(&self) -> Option<&str> {
        self.branch().filter(|b| !is_default_branch(b))
    }
    pub fn has_linked(&self) -> bool {
        self.listed().next().is_some()
    }
    /// Whether it has rows under it to fold away.
    pub fn can_fold(&self) -> bool {
        self.has_linked() || !self.children.is_empty()
    }
    /// The folder's own view plus one per linked worktree.
    pub fn own_views(&self) -> Vec<PathBuf> {
        let mut v = vec![self.path.clone()];
        v.extend(self.listed().map(|(_, w)| w.path.clone()));
        v
    }
    /// Its own views and every descendant's.
    pub fn view_paths(&self) -> Vec<PathBuf> {
        let mut v = self.own_views();
        v.extend(self.children.iter().flat_map(Folder::view_paths));
        v
    }
}

/// `base`, or "base 2", "base 3"… whichever isn't in `taken`.
pub fn unique_name(base: &str, taken: &[&str]) -> String {
    (1..)
        .map(|i| if i == 1 { base.to_string() } else { format!("{base} {i}") })
        .find(|n| !taken.contains(&n.as_str()))
        .expect("a free name")
}

/// Every folder of `roots`, depth first, with its depth. Sidebar rows index into this.
pub fn flatten(roots: &[Folder]) -> Vec<(usize, &Folder)> {
    fn go<'a>(list: &'a [Folder], d: usize, out: &mut Vec<(usize, &'a Folder)>) {
        for f in list {
            out.push((d, f));
            go(&f.children, d + 1, out);
        }
    }
    let mut out = Vec::new();
    go(roots, 0, &mut out);
    out
}

/// In a `flatten` list: the parent of entry `i`, if it isn't top-level.
pub fn parent_of(flat: &[(usize, &Folder)], i: usize) -> Option<usize> {
    let d = flat[i].0.checked_sub(1)?;
    flat[..i].iter().rposition(|(e, _)| *e == d)
}

/// In a `flatten` list: entry `i`'s index among its siblings.
pub fn sibling_index(flat: &[(usize, &Folder)], i: usize) -> usize {
    let d = flat[i].0;
    let from = parent_of(flat, i).map_or(0, |p| p + 1);
    flat[from..i].iter().filter(|(e, _)| *e == d).count()
}

/// End (exclusive) of entry `i` and its descendants in a `flatten` list.
pub fn flat_subtree_end(flat: &[(usize, &Folder)], i: usize) -> usize {
    let d = flat[i].0;
    flat[i + 1..].iter().position(|(e, _)| *e <= d).map_or(flat.len(), |k| i + 1 + k)
}

/// The folder at `path`, anywhere under `list`.
pub fn find_mut<'a>(list: &'a mut [Folder], path: &Path) -> Option<&'a mut Folder> {
    for f in list {
        if f.path == path {
            return Some(f);
        }
        if let Some(x) = find_mut(&mut f.children, path) {
            return Some(x);
        }
    }
    None
}

/// Take the folder at `path` (and its children) out of `list`: it, its parent's path (`None` at
/// the top level) and its index among its siblings.
pub fn take(list: &mut Vec<Folder>, path: &Path) -> Option<(Folder, Option<PathBuf>, usize)> {
    if let Some(i) = list.iter().position(|f| f.path == path) {
        return Some((list.remove(i), None, i));
    }
    for f in list.iter_mut() {
        if let Some((x, parent, i)) = take(&mut f.children, path) {
            return Some((x, parent.or_else(|| Some(f.path.clone())), i));
        }
    }
    None
}

/// Run `f` on every folder under `list`.
pub fn each_mut(list: &mut [Folder], f: &mut impl FnMut(&mut Folder)) {
    for x in list {
        f(x);
        each_mut(&mut x.children, f);
    }
}

/// Fold key of a folder in `App::folded`.
pub fn folder_key(p: &Path) -> String {
    format!("p:{}", p.display())
}

/// A sidebar row. Folders are named by their index in `flatten` and carry their depth.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Row {
    /// (folder, depth).
    Folder(usize, usize),
    /// A folder's linked worktree: (folder, worktree index, depth).
    Wt(usize, usize, usize),
    /// The name being typed for a new folder or worktree, as the first child of its parent:
    /// (parent folder, depth).
    New(usize, usize),
}

impl Row {
    /// The folder this row is or belongs to.
    pub fn folder(self) -> usize {
        match self {
            Row::Folder(f, _) | Row::Wt(f, _, _) | Row::New(f, _) => f,
        }
    }
    /// Tree depth.
    pub fn level(self) -> usize {
        match self {
            Row::Folder(_, d) | Row::Wt(_, _, d) | Row::New(_, d) => d,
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

/// Something to remove from the sidebar. Named by path, not by position: a menu or y/n prompt
/// can stay open while an agent's `pmux ws rm` / `project add` shifts the tree, and must still act
/// on what it was opened for (or on nothing).
#[derive(Clone)]
pub enum Close {
    /// A folder and everything under it leave the sidebar (files stay).
    Folder(PathBuf),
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
    /// Add a folder under this one (`None`: under the selected row's).
    AddProject(Option<PathBuf>),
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
    /// Run this scheduled job now.
    RunJob(String),
    /// Turn this scheduled job on or off.
    EnableJob(String, bool),
    /// Show this pane (a job's last run).
    ShowPane(u32),
    /// Show a job's past run: (index into `App::jobs`, into its runs).
    ShowRun(usize, usize),
    /// Open what a job's run made: (index into `App::jobs`, into its runs).
    OpenResults(usize, usize),
    /// Forget a job's past run, with its log and results: (index into `App::jobs`, into its runs).
    DeleteRun(usize, usize),
    /// Open this job file.
    EditJob(PathBuf),
    /// Move this job's file to the Trash and forget its runs.
    DeleteJob(String),
    /// Make a job file for this folder.
    NewJob(PathBuf),
    /// A git panel action.
    Git(super::GitAction),
    /// Move a panel to the dock on this side.
    Dock(super::Panel, super::Side),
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
    /// Add a folder under the one at this path.
    AddProject(PathBuf),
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

/// Where a dragged folder lands: under `parent` (`None`: top level), at sibling index `index`
/// counted before it's taken out.
#[derive(Clone, PartialEq, Debug)]
pub struct Drop {
    pub parent: Option<PathBuf>,
    pub index: usize,
}

/// A left-press on a folder row: a click on release, or a reorder drag once it moves.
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
    /// A dock's edge facing the panes.
    Dock(super::Side),
    /// The line above the `.1`th panel stacked in a dock.
    Split(super::Side, usize),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtree_and_view_remove() {
        let rows = [Row::Folder(0, 0), Row::Folder(1, 1), Row::Wt(1, 1, 2), Row::Folder(2, 1), Row::Folder(3, 0)];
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
    fn flat_tree_navigation() {
        let f = |n: &str, children: Vec<Folder>| Folder { children, ..Folder::missing(PathBuf::from(n)) };
        let mut roots =
            vec![f("/a", vec![f("/a/x", vec![f("/a/x/deep", vec![])]), f("/a/y", vec![])]), f("/b", vec![])];
        let flat = flatten(&roots);
        let names: Vec<(usize, &str)> = flat.iter().map(|(d, x)| (*d, x.name.as_str())).collect();
        assert_eq!(names, [(0, "a"), (1, "x"), (2, "deep"), (1, "y"), (0, "b")]);
        assert_eq!((parent_of(&flat, 0), parent_of(&flat, 2), parent_of(&flat, 3)), (None, Some(1), Some(0)));
        assert_eq!((sibling_index(&flat, 3), sibling_index(&flat, 4)), (1, 1));
        assert_eq!((flat_subtree_end(&flat, 0), flat_subtree_end(&flat, 1), flat_subtree_end(&flat, 4)), (4, 3, 5));

        let (x, parent, i) = take(&mut roots, Path::new("/a/x")).unwrap();
        assert_eq!((x.children.len(), parent.as_deref(), i), (1, Some(Path::new("/a")), 0));
        find_mut(&mut roots, Path::new("/b")).unwrap().children.push(x);
        let mut seen = Vec::new();
        each_mut(&mut roots, &mut |x| seen.push(x.name.clone()));
        assert_eq!(seen, ["a", "y", "b", "x", "deep"]);
        assert_eq!(unique_name("a", &["a", "a 2"]), "a 3");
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
