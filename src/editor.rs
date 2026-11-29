//! A text buffer for editor panes: lines, a cursor with an optional selection, undo/redo, save.
//! Positions are (line, column) with the column counted in chars. No rendering or input here.
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// Display width of a tab, in cells.
pub const TAB: usize = 4;
/// Typing within this long of the last edit joins its undo step.
const UNDO_JOIN: Duration = Duration::from_millis(800);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

impl Pos {
    pub fn new(line: usize, col: usize) -> Self {
        Pos { line, col }
    }
}

/// Most undo steps kept.
const UNDO_MAX: usize = 500;

/// One undo (or redo) step, as a line diff: replace lines `start..start + len` of the buffer
/// with `lines`, and put the cursor at `cur`. Only changed lines are stored, not the buffer.
struct Step {
    start: usize,
    len: usize,
    lines: Vec<String>,
    cur: Pos,
}

impl Step {
    /// Apply to `lines`; returns the step that reverts it (with cursor `cur`).
    fn apply(self, lines: &mut Vec<String>, cur: Pos) -> Step {
        let len = self.lines.len();
        let removed: Vec<String> = lines.splice(self.start..self.start + self.len, self.lines).collect();
        Step { start: self.start, len, lines: removed, cur }
    }
}

/// What kind of edit last happened, to group typing into one undo step.
#[derive(Clone, Copy, PartialEq, Eq)]
enum EditKind {
    Insert,
    Delete,
    Other,
}

/// One open file. Every text change goes through `checkpoint`, which bumps `version`;
/// derived state (highlights, search matches, `modified`) is recomputed lazily against it.
pub struct Editor {
    pub path: PathBuf,
    pub lines: Vec<String>,
    pub cur: Pos,
    /// Selection start; the selection runs between `anchor` and `cur`.
    pub anchor: Option<Pos>,
    /// Column the cursor tries to keep on up/down moves (display cells).
    want_x: Option<usize>,
    /// First visible line and display column.
    pub top: usize,
    pub left: usize,
    crlf: bool,
    undo: std::collections::VecDeque<Step>,
    redo: Vec<Step>,
    /// The text as of the last undo step boundary; the edits since are diffed against it when
    /// the step closes (`close_step`).
    base: Vec<String>,
    /// Cursor when the open step began.
    base_cur: Pos,
    last_edit: Option<(EditKind, Instant)>,
    /// Lines as last saved, to tell whether the buffer is modified.
    saved: Vec<String>,
    /// `modified()` as of a `version` (comparing every line each frame is O(file)).
    modified_at: std::cell::Cell<(u64, bool)>,
    /// ⌘W pressed once on a modified buffer: the next one discards.
    pub close_armed: bool,
    /// The file's modification time when last read or written: another program (an agent)
    /// changed it when the file's differs.
    disk: Option<SystemTime>,
    /// ⌘S pressed once on a file changed on disk: the next one overwrites it.
    save_armed: bool,
    /// Tree-sitter language, if we have one for this file.
    pub lang: Option<&'static str>,
    /// A language pmux could install for this file (offered above the text), when it has none.
    pub offer: Option<&'static crate::languages::Entry>,
    /// Highlight spans per line, as of `hl_version`. Computed off the UI thread (`highlight_job`);
    /// until a fresh result lands, edits shift these by whole lines so colors stay put.
    pub hl: Vec<Vec<crate::syntax::Span>>,
    /// Bumped on every text change.
    version: u64,
    hl_version: u64,
    /// A highlight job is running (at most one per buffer).
    hl_busy: bool,
    /// The find bar (⌘F), when open.
    pub search: Option<Search>,
}

/// In-file search, as Zed's buffer search bar: incremental, all matches highlighted.
pub struct Search {
    pub query: String,
    /// Match case (off by default, as in Zed).
    pub case: bool,
    /// The bar has the keyboard (else the text does, with the bar still open).
    pub focused: bool,
    /// Where the cursor was when the query last changed from empty: typing searches from here.
    origin: Pos,
    /// Matches as `[start, end)` per line, ordered, as of `version`.
    pub matches: Vec<(Pos, Pos)>,
    version: u64,
}

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

fn read_text(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if bytes.contains(&0) {
        return Err("binary file".into());
    }
    String::from_utf8(bytes).map_err(|_| "not UTF-8 text".to_string())
}

fn split_lines(text: &str) -> Vec<String> {
    text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_string()).collect()
}

fn byte(s: &str, col: usize) -> usize {
    s.char_indices().nth(col).map_or(s.len(), |(i, _)| i)
}

fn len(s: &str) -> usize {
    s.chars().count()
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Char class for word motion: 0 space, 1 word, 2 punctuation.
fn class(c: char) -> u8 {
    if c.is_whitespace() {
        0
    } else if is_word(c) {
        1
    } else {
        2
    }
}

impl Editor {
    pub fn open(path: &Path) -> Result<Self, String> {
        let disk = mtime(path);
        let text = read_text(path)?;
        let mut e = Self::from_text(path.to_path_buf(), &text);
        e.disk = disk;
        Ok(e)
    }

    pub fn from_text(path: PathBuf, text: &str) -> Self {
        let crlf = text.contains("\r\n");
        let lines = split_lines(text);
        let lang = crate::syntax::lang_for(&path);
        let offer = if lang.is_none() { crate::languages::offer_for(&path) } else { None };
        let saved_copy = lines.clone();
        Editor {
            path,
            saved: lines.clone(),
            modified_at: std::cell::Cell::new((1, false)),
            lines,
            cur: Pos::default(),
            anchor: None,
            want_x: None,
            top: 0,
            left: 0,
            crlf,
            undo: Default::default(),
            redo: vec![],
            base: saved_copy,
            base_cur: Pos::default(),
            last_edit: None,
            close_armed: false,
            disk: None,
            save_armed: false,
            lang,
            offer,
            hl: vec![],
            version: 1,
            hl_version: 0,
            hl_busy: false,
            search: None,
        }
    }

    /// Work for a background highlight, if the text changed since the last one and none is
    /// running: (version, language, source). Hand the result to `set_highlight`.
    pub fn highlight_job(&mut self) -> Option<(u64, &'static str, String)> {
        if self.hl_busy || self.hl_version == self.version {
            return None;
        }
        let Some(lang) = self.lang else {
            self.hl_version = self.version;
            return None;
        };
        self.hl_busy = true;
        Some((self.version, lang, self.lines.join("\n")))
    }

    /// The installed languages changed: pick this file's language again and re-highlight (a
    /// markdown file's code fences may have gained one too).
    pub fn relang(&mut self) {
        self.lang = crate::syntax::lang_for(&self.path);
        self.offer = if self.lang.is_none() { crate::languages::offer_for(&self.path) } else { None };
        self.version += 1;
    }

    /// A background highlight of `version` finished.
    pub fn set_highlight(&mut self, version: u64, hl: Vec<Vec<crate::syntax::Span>>) {
        self.hl_busy = false;
        if version > self.hl_version {
            self.hl_version = version;
            self.hl = hl;
        }
    }

    /// Keep stale highlights on their lines: `n` lines were removed (n < 0) or inserted after `line`.
    fn shift_hl(&mut self, line: usize, n: isize) {
        let at = (line + 1).min(self.hl.len());
        if n < 0 {
            let end = (at + n.unsigned_abs()).min(self.hl.len());
            self.hl.drain(at..end);
        } else {
            self.hl.splice(at..at, std::iter::repeat_n(Vec::new(), n as usize));
        }
    }

    pub fn text(&self) -> String {
        self.lines.join(if self.crlf { "\r\n" } else { "\n" })
    }

    /// Differs from the file as last saved (undoing back to it counts as unmodified).
    pub fn modified(&self) -> bool {
        let (v, m) = self.modified_at.get();
        if v == self.version {
            return m;
        }
        let m = self.lines != self.saved;
        self.modified_at.set((self.version, m));
        m
    }

    /// Write the buffer to its file. If another program changed the file since it was read,
    /// refuse once (the second save overwrites).
    pub fn save(&mut self) -> Result<(), String> {
        if self.changed_on_disk() && !std::mem::replace(&mut self.save_armed, true) {
            return Err("it changed on disk since it was opened: save again to overwrite".into());
        }
        std::fs::write(&self.path, self.text()).map_err(|e| e.to_string())?;
        self.disk = mtime(&self.path);
        self.saved = self.lines.clone();
        self.modified_at.set((self.version, false));
        self.close_armed = false;
        self.save_armed = false;
        Ok(())
    }

    /// The file on disk is not the one last read or written here.
    pub fn changed_on_disk(&self) -> bool {
        self.disk.is_some() && mtime(&self.path) != self.disk
    }

    /// Re-read the file (it changed on disk), keeping the cursor and scroll where they can stay.
    /// Undo history is dropped: its steps describe the old text.
    pub fn reload(&mut self) -> Result<(), String> {
        let disk = mtime(&self.path);
        let text = read_text(&self.path)?;
        self.crlf = text.contains("\r\n");
        self.lines = split_lines(&text);
        self.saved = self.lines.clone();
        self.base = self.lines.clone();
        self.disk = disk;
        self.undo.clear();
        self.redo.clear();
        self.last_edit = None;
        self.anchor = None;
        self.want_x = None;
        self.cur = self.clamp(self.cur);
        self.base_cur = self.cur;
        self.clamp_top();
        self.version += 1;
        self.modified_at.set((self.version, false));
        self.close_armed = false;
        self.save_armed = false;
        Ok(())
    }

    pub fn name(&self) -> String {
        crate::util::file_name(&self.path)
    }

    // ---- positions ----

    fn line_len(&self, l: usize) -> usize {
        len(&self.lines[l])
    }

    fn clamp(&self, p: Pos) -> Pos {
        let line = p.line.min(self.lines.len() - 1);
        Pos::new(line, p.col.min(self.line_len(line)))
    }

    fn end(&self) -> Pos {
        let l = self.lines.len() - 1;
        Pos::new(l, self.line_len(l))
    }

    /// Display cell of a column (tabs expand to the next stop).
    pub fn x_of(&self, p: Pos) -> usize {
        let mut x = 0;
        for c in self.lines[p.line].chars().take(p.col) {
            x = if c == '\t' { (x / TAB + 1) * TAB } else { x + 1 };
        }
        x
    }

    /// Column nearest to display cell `x` on line `l`.
    pub fn col_at(&self, l: usize, x: usize) -> usize {
        let mut cx = 0;
        for (i, c) in self.lines[l].chars().enumerate() {
            let nx = if c == '\t' { (cx / TAB + 1) * TAB } else { cx + 1 };
            if x < nx {
                return if x - cx > (nx - cx) / 2 { i + 1 } else { i };
            }
            cx = nx;
        }
        self.line_len(l)
    }

    fn prev(&self, p: Pos) -> Pos {
        if p.col > 0 {
            Pos::new(p.line, p.col - 1)
        } else if p.line > 0 {
            Pos::new(p.line - 1, self.line_len(p.line - 1))
        } else {
            p
        }
    }

    fn next(&self, p: Pos) -> Pos {
        if p.col < self.line_len(p.line) {
            Pos::new(p.line, p.col + 1)
        } else if p.line + 1 < self.lines.len() {
            Pos::new(p.line + 1, 0)
        } else {
            p
        }
    }

    /// Start of the word before `p` (skipping whitespace, then one run of a class).
    fn word_left(&self, mut p: Pos) -> Pos {
        if p.col == 0 {
            return self.prev(p);
        }
        let chars: Vec<char> = self.lines[p.line].chars().collect();
        while p.col > 0 && chars[p.col - 1].is_whitespace() {
            p.col -= 1;
        }
        if p.col > 0 {
            let k = class(chars[p.col - 1]);
            while p.col > 0 && class(chars[p.col - 1]) == k {
                p.col -= 1;
            }
        }
        p
    }

    fn word_right(&self, mut p: Pos) -> Pos {
        let chars: Vec<char> = self.lines[p.line].chars().collect();
        if p.col >= chars.len() {
            return self.next(p);
        }
        while p.col < chars.len() && chars[p.col].is_whitespace() {
            p.col += 1;
        }
        if p.col < chars.len() {
            let k = class(chars[p.col]);
            while p.col < chars.len() && class(chars[p.col]) == k {
                p.col += 1;
            }
        }
        p
    }

    /// First non-blank column, or 0 if the cursor is already there (Home toggles).
    fn smart_home(&self, p: Pos) -> Pos {
        let ind = self.lines[p.line].chars().take_while(|c| c.is_whitespace()).count();
        Pos::new(p.line, if p.col == ind { 0 } else { ind })
    }

    // ---- selection ----

    /// The selection, ordered, if non-empty.
    pub fn selection(&self) -> Option<(Pos, Pos)> {
        let a = self.anchor?;
        (a != self.cur).then(|| if a < self.cur { (a, self.cur) } else { (self.cur, a) })
    }

    pub fn selected_text(&self) -> Option<String> {
        let (a, b) = self.selection()?;
        Some(self.slice(a, b))
    }

    fn slice(&self, a: Pos, b: Pos) -> String {
        if a.line == b.line {
            let l = &self.lines[a.line];
            return l[byte(l, a.col)..byte(l, b.col)].to_string();
        }
        let mut s = self.lines[a.line][byte(&self.lines[a.line], a.col)..].to_string();
        for l in &self.lines[a.line + 1..b.line] {
            s.push('\n');
            s.push_str(l);
        }
        s.push('\n');
        s.push_str(&self.lines[b.line][..byte(&self.lines[b.line], b.col)]);
        s
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(Pos::default());
        self.cur = self.end();
    }

    /// Select the word under `p` (double-click).
    pub fn select_word(&mut self, p: Pos) {
        let p = self.clamp(p);
        let chars: Vec<char> = self.lines[p.line].chars().collect();
        let Some(&c) = chars.get(p.col).or_else(|| p.col.checked_sub(1).and_then(|i| chars.get(i))) else {
            return self.set_cursor(p, false);
        };
        let k = class(c);
        let mut a = p.col.min(chars.len() - 1);
        let mut b = a;
        while a > 0 && class(chars[a - 1]) == k {
            a -= 1;
        }
        while b < chars.len() && class(chars[b]) == k {
            b += 1;
        }
        self.anchor = Some(Pos::new(p.line, a));
        self.cur = Pos::new(p.line, b);
    }

    /// Place the cursor; `extend` keeps (or starts) a selection.
    pub fn set_cursor(&mut self, p: Pos, extend: bool) {
        if extend {
            self.anchor.get_or_insert(self.cur);
        } else {
            self.anchor = None;
        }
        self.cur = self.clamp(p);
        self.want_x = None;
    }

    pub fn clear_selection(&mut self) {
        self.anchor = None;
    }

    // ---- motion ----

    pub fn move_to(&mut self, m: Move, extend: bool) {
        // Without shift, left/right on a selection collapse it to that side.
        if !extend {
            if let Some((a, b)) = self.selection() {
                match m {
                    Move::Left => return self.set_cursor(a, false),
                    Move::Right => return self.set_cursor(b, false),
                    _ => {}
                }
            }
        }
        let c = self.cur;
        let vertical = |e: &mut Self, dl: isize| {
            let x = e.want_x.unwrap_or_else(|| e.x_of(c));
            let l = c.line as isize + dl;
            let p = if l < 0 {
                Pos::default()
            } else if l as usize >= e.lines.len() {
                e.end()
            } else {
                Pos::new(l as usize, e.col_at(l as usize, x))
            };
            (p, x)
        };
        let (p, keep_x) = match m {
            Move::Left => (self.prev(c), None),
            Move::Right => (self.next(c), None),
            Move::WordLeft => (self.word_left(c), None),
            Move::WordRight => (self.word_right(c), None),
            Move::Home => (self.smart_home(c), None),
            Move::End => (Pos::new(c.line, self.line_len(c.line)), None),
            Move::Up(n) => {
                let (p, x) = vertical(self, -(n as isize));
                (p, Some(x))
            }
            Move::Down(n) => {
                let (p, x) = vertical(self, n as isize);
                (p, Some(x))
            }
            Move::DocStart => (Pos::default(), None),
            Move::DocEnd => (self.end(), None),
        };
        self.set_cursor(p, extend);
        self.want_x = keep_x;
    }

    // ---- editing ----

    fn checkpoint(&mut self, kind: EditKind) {
        let now = Instant::now();
        let join = kind != EditKind::Other && self.last_edit.is_some_and(|(k, t)| k == kind && now - t < UNDO_JOIN);
        if !join {
            self.close_step();
            self.base_cur = self.cur;
        }
        self.last_edit = Some((kind, now));
        self.version += 1;
        self.redo.clear();
        self.close_armed = false;
    }

    /// Remove `a..b` (ordered) and put the cursor at `a`.
    fn remove(&mut self, a: Pos, b: Pos) {
        let tail = self.lines[b.line][byte(&self.lines[b.line], b.col)..].to_string();
        let l = &mut self.lines[a.line];
        l.truncate(byte(l, a.col));
        l.push_str(&tail);
        self.lines.drain(a.line + 1..=b.line);
        self.shift_hl(a.line, -((b.line - a.line) as isize));
        self.cur = a;
        self.anchor = None;
        self.want_x = None;
    }

    /// Insert `s` at the cursor, replacing the selection.
    fn insert_raw(&mut self, s: &str) {
        if let Some((a, b)) = self.selection() {
            self.remove(a, b);
        }
        self.anchor = None;
        let c = self.cur;
        let line = &self.lines[c.line];
        let at = byte(line, c.col);
        let tail = line[at..].to_string();
        let head = line[..at].to_string();
        let mut parts = s.split('\n').map(|p| p.strip_suffix('\r').unwrap_or(p));
        let first = parts.next().unwrap_or("");
        let rest: Vec<&str> = parts.collect();
        if rest.is_empty() {
            self.lines[c.line] = format!("{head}{first}{tail}");
            self.cur = Pos::new(c.line, c.col + len(first));
        } else {
            self.lines[c.line] = format!("{head}{first}");
            let last = rest.len() - 1;
            let new: Vec<String> = rest
                .iter()
                .enumerate()
                .map(|(i, p)| if i == last { format!("{p}{tail}") } else { p.to_string() })
                .collect();
            self.cur = Pos::new(c.line + rest.len(), len(rest[last]));
            self.lines.splice(c.line + 1..c.line + 1, new);
            self.shift_hl(c.line, rest.len() as isize);
        }
        self.want_x = None;
    }

    /// Typed text (one undo step per burst of typing).
    pub fn type_str(&mut self, s: &str) {
        let kind = if self.selection().is_some() || s.contains('\n') { EditKind::Other } else { EditKind::Insert };
        self.checkpoint(kind);
        self.insert_raw(s);
    }

    /// Pasted or otherwise inserted text: its own undo step.
    pub fn insert(&mut self, s: &str) {
        self.checkpoint(EditKind::Other);
        self.insert_raw(s);
    }

    /// Enter: new line keeping the current indentation.
    pub fn newline(&mut self) {
        let ind: String = self.lines[self.cur.line].chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        let ind = if self.selection().is_none() && self.cur.col < len(&ind) {
            ind.chars().take(self.cur.col).collect()
        } else {
            ind
        };
        self.insert(&format!("\n{ind}"));
    }

    /// The file's indent unit: a tab if any line starts with one, else spaces.
    fn indent_unit(&self) -> String {
        if self.lines.iter().any(|l| l.starts_with('\t')) {
            "\t".into()
        } else {
            " ".repeat(TAB)
        }
    }

    /// Tab: indent the selected lines, else insert to the next tab stop.
    pub fn tab(&mut self) {
        let unit = self.indent_unit();
        match self.selection() {
            Some((a, b)) if a.line != b.line => self.indent(1),
            _ if unit == "\t" => self.type_str("\t"),
            _ => {
                let x = self.x_of(self.cur);
                self.type_str(&" ".repeat(TAB - x % TAB));
            }
        }
    }

    /// Indent (`dir` > 0) or dedent the lines touched by the cursor/selection.
    pub fn indent(&mut self, dir: i32) {
        let (a, b) = self.selection().unwrap_or((self.cur, self.cur));
        let last = if b.line > a.line && b.col == 0 { b.line - 1 } else { b.line };
        let unit = self.indent_unit();
        self.checkpoint(EditKind::Other);
        let shift = |e: &mut Self, l: usize| -> isize {
            if dir > 0 {
                if e.lines[l].is_empty() {
                    return 0;
                }
                e.lines[l].insert_str(0, &unit);
                len(&unit) as isize
            } else {
                let n = if e.lines[l].starts_with('\t') {
                    1
                } else {
                    e.lines[l].chars().take(TAB).take_while(|c| *c == ' ').count()
                };
                e.lines[l].drain(..n);
                -(n as isize)
            }
        };
        let mut moved = (0isize, 0isize);
        for l in a.line..=last {
            let d = shift(self, l);
            if l == self.cur.line {
                moved.0 = d;
            }
            if Some(l) == self.anchor.map(|p| p.line) {
                moved.1 = d;
            }
        }
        let adj = |p: Pos, d: isize, e: &Self| e.clamp(Pos::new(p.line, (p.col as isize + d).max(0) as usize));
        self.cur = adj(self.cur, moved.0, self);
        self.anchor = self.anchor.map(|p| adj(p, moved.1, self));
    }

    /// Backspace / Delete over the selection, else the span `m` covers from the cursor.
    pub fn delete(&mut self, m: Move) {
        if let Some((a, b)) = self.selection() {
            self.checkpoint(EditKind::Other);
            return self.remove(a, b);
        }
        let c = self.cur;
        let p = match m {
            Move::Left => {
                // In leading spaces, Backspace removes back to the previous tab stop.
                let line = &self.lines[c.line];
                let x = self.x_of(c);
                let blank = line.chars().take(c.col).all(|ch| ch == ' ');
                if blank && c.col > 0 && !line.starts_with('\t') {
                    Pos::new(c.line, c.col - ((x - 1) % TAB + 1).min(c.col))
                } else {
                    self.prev(c)
                }
            }
            Move::Right => self.next(c),
            Move::WordLeft => self.word_left(c),
            Move::WordRight => self.word_right(c),
            Move::Home => Pos::new(c.line, 0),
            Move::End => Pos::new(c.line, self.line_len(c.line)),
            _ => return,
        };
        if p == c {
            return;
        }
        self.checkpoint(EditKind::Delete);
        let (a, b) = if p < c { (p, c) } else { (c, p) };
        self.remove(a, b);
    }

    /// Cut: the selection, else the whole line (as Zed does).
    pub fn cut(&mut self) -> String {
        if let Some(s) = self.selected_text() {
            self.delete(Move::Left);
            return s;
        }
        let l = self.cur.line;
        self.checkpoint(EditKind::Other);
        let s = format!("{}\n", self.lines[l]);
        if self.lines.len() > 1 {
            self.lines.remove(l);
            if l < self.hl.len() {
                self.hl.remove(l);
            }
        } else {
            self.lines[0].clear();
        }
        self.cur = self.clamp(Pos::new(l, 0));
        s
    }

    /// Copy: the selection, else the whole line.
    pub fn copy(&self) -> String {
        self.selected_text().unwrap_or_else(|| format!("{}\n", self.lines[self.cur.line]))
    }

    pub fn undo(&mut self) {
        self.swap(true);
    }

    pub fn redo(&mut self) {
        self.swap(false);
    }

    /// End the open undo step: diff the text against `base` (common lines at both ends
    /// skipped) and push what changed. O(lines) compares, but nothing is copied but the change.
    fn close_step(&mut self) {
        let (old, new) = (&self.base, &self.lines);
        let pre = old.iter().zip(new).take_while(|(a, b)| a == b).count();
        let max_suf = old.len().min(new.len()) - pre;
        let suf = old.iter().rev().zip(new.iter().rev()).take(max_suf).take_while(|(a, b)| a == b).count();
        if pre == old.len() && pre == new.len() {
            return; // no change
        }
        let (old_n, new_n) = (old.len() - pre - suf, new.len() - pre - suf);
        let changed = new[pre..pre + new_n].to_vec();
        let lines: Vec<String> = self.base.splice(pre..pre + old_n, changed).collect();
        self.undo.push_back(Step { start: pre, len: new_n, lines, cur: self.base_cur });
        if self.undo.len() > UNDO_MAX {
            self.undo.pop_front();
        }
    }

    fn swap(&mut self, undo: bool) {
        self.close_step();
        let step = if undo { self.undo.pop_back() } else { self.redo.pop() };
        let Some(s) = step else { return };
        let target = s.cur;
        // Apply to the text and to `base` alike (they're equal once the step is closed).
        let mirror = Step { start: s.start, len: s.len, lines: s.lines.clone(), cur: s.cur };
        let back = s.apply(&mut self.lines, self.cur);
        mirror.apply(&mut self.base, self.cur);
        if undo {
            self.redo.push(back);
        } else {
            self.undo.push_back(back);
        }
        self.cur = self.clamp(target);
        self.base_cur = self.cur;
        self.anchor = None;
        self.want_x = None;
        self.last_edit = None;
        self.version += 1;
    }

    // ---- search ----

    /// ⌘F: open the find bar (or focus it), seeded with a one-line selection.
    pub fn open_search(&mut self) {
        let seed = self.selected_text().filter(|t| !t.contains('\n'));
        let origin = self.selection().map_or(self.cur, |(a, _)| a);
        let s = self.search.get_or_insert_with(|| Search {
            query: String::new(),
            case: false,
            focused: true,
            origin,
            matches: vec![],
            version: 0,
        });
        s.focused = true;
        s.origin = origin;
        if let Some(q) = seed {
            s.query = q;
        }
        s.version = 0;
        self.refresh_search();
    }

    pub fn close_search(&mut self) {
        self.search = None;
    }

    /// Recompute matches if the text or query changed.
    pub fn refresh_search(&mut self) {
        let Some(s) = &mut self.search else { return };
        if s.version == self.version {
            return;
        }
        s.version = self.version;
        s.matches = find_all(&self.lines, &s.query, s.case);
    }

    /// Change the query (typing in the bar): select the first match from where the search began.
    pub fn set_query(&mut self, q: String) {
        let here = self.selection().map_or(self.cur, |(a, _)| a);
        let Some(s) = &mut self.search else { return };
        if s.query.is_empty() {
            s.origin = here;
        }
        s.query = q;
        s.version = 0;
        let origin = s.origin;
        self.refresh_search();
        self.select_match(origin, true);
    }

    pub fn toggle_case(&mut self) {
        let Some(s) = &mut self.search else { return };
        s.case = !s.case;
        let q = s.query.clone();
        self.set_query(q);
    }

    /// Select the next match (`forward`) or the previous one, wrapping around.
    pub fn find_step(&mut self, forward: bool) {
        self.refresh_search();
        let from = self.selection().map_or(self.cur, |(a, _)| a);
        if forward {
            self.select_match(Pos::new(from.line, from.col + 1), true);
        } else {
            self.select_match(from, false);
        }
    }

    /// Select the first match starting at/after `p` (`forward`), or the last before `p`.
    fn select_match(&mut self, p: Pos, forward: bool) {
        let Some(s) = &self.search else { return };
        let m = &s.matches;
        let hit = if forward {
            m.iter().find(|(a, _)| *a >= p).or(m.first())
        } else {
            m.iter().rev().find(|(a, _)| *a < p).or(m.last())
        };
        if let Some(&(a, b)) = hit {
            self.anchor = Some(a);
            self.cur = b;
            self.want_x = None;
        }
    }

    /// The selected match's 1-based number, if the selection is one.
    pub fn match_index(&self) -> Option<usize> {
        let s = self.search.as_ref()?;
        let sel = self.selection()?;
        s.matches.binary_search(&sel).ok().map(|i| i + 1)
    }

    // ---- scrolling ----

    /// Keep the cursor inside a `rows` × `cols` viewport, with a small margin.
    pub fn reveal(&mut self, rows: usize, cols: usize) {
        let m = 3.min(rows.saturating_sub(1) / 2);
        let l = self.cur.line;
        if l < self.top + m {
            self.top = l.saturating_sub(m);
        } else if l + m + 1 > self.top + rows {
            self.top = (l + m + 1).saturating_sub(rows);
        }
        let x = self.x_of(self.cur);
        if x < self.left {
            self.left = x.saturating_sub(4);
        } else if x + 1 > self.left + cols {
            self.left = x + 5 - cols.min(x + 5);
        }
        self.clamp_top();
    }

    pub fn scroll(&mut self, lines: isize) {
        self.top = (self.top as isize + lines).max(0) as usize;
        self.clamp_top();
    }

    /// Scroll no further than the last line at the top (as Zed does).
    fn clamp_top(&mut self) {
        self.top = self.top.min(self.lines.len().saturating_sub(1));
    }
}

/// Every occurrence of `q` in `lines`, non-overlapping, as char positions. Matches never span lines.
fn find_all(lines: &[String], q: &str, case: bool) -> Vec<(Pos, Pos)> {
    let fold = |c: char| if case { c } else { c.to_lowercase().next().unwrap_or(c) };
    let q: Vec<char> = q.chars().map(fold).collect();
    let mut out = vec![];
    if q.is_empty() {
        return out;
    }
    for (l, line) in lines.iter().enumerate() {
        let cs: Vec<char> = line.chars().map(fold).collect();
        let mut i = 0;
        while i + q.len() <= cs.len() {
            if cs[i..i + q.len()] == q[..] {
                out.push((Pos::new(l, i), Pos::new(l, i + q.len())));
                i += q.len();
            } else {
                i += 1;
            }
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Move {
    Left,
    Right,
    WordLeft,
    WordRight,
    Home,
    End,
    Up(usize),
    Down(usize),
    DocStart,
    DocEnd,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ed(s: &str) -> Editor {
        Editor::from_text(PathBuf::from("/tmp/x"), s)
    }

    #[test]
    fn insert_and_newline_keep_indent() {
        let mut e = ed("    foo");
        e.move_to(Move::End, false);
        e.newline();
        e.type_str("bar");
        assert_eq!(e.text(), "    foo\n    bar");
        assert!(e.modified());
        e.undo();
        assert_eq!(e.text(), "    foo\n    ");
        e.undo();
        assert_eq!(e.text(), "    foo");
        assert!(!e.modified());
        e.redo();
        e.redo();
        assert_eq!(e.text(), "    foo\n    bar");
        assert!(e.modified(), "cached answer follows redo");
    }

    #[test]
    fn multiline_insert_and_delete_selection() {
        let mut e = ed("abc\ndef");
        e.set_cursor(Pos::new(0, 1), false);
        e.insert("X\nY\nZ");
        assert_eq!(e.text(), "aX\nY\nZbc\ndef");
        assert_eq!(e.cur, Pos::new(2, 1));
        e.set_cursor(Pos::new(0, 1), false);
        e.set_cursor(Pos::new(3, 1), true);
        assert_eq!(e.selected_text().unwrap(), "X\nY\nZbc\nd");
        e.delete(Move::Left);
        assert_eq!(e.text(), "aef");
    }

    #[test]
    fn word_motion_and_backspace() {
        let mut e = ed("let foo_bar = 1;");
        e.move_to(Move::End, false);
        e.move_to(Move::WordLeft, false);
        assert_eq!(e.cur.col, 15);
        e.move_to(Move::WordLeft, false);
        assert_eq!(e.cur.col, 14);
        e.move_to(Move::WordLeft, false);
        e.move_to(Move::WordLeft, false);
        assert_eq!(e.cur.col, 4);
        e.delete(Move::WordRight);
        assert_eq!(e.text(), "let  = 1;");
    }

    #[test]
    fn tabs_and_columns() {
        let mut e = ed("\tx\nabcdefgh");
        assert_eq!(e.x_of(Pos::new(0, 1)), 4);
        e.set_cursor(Pos::new(1, 6), false);
        e.move_to(Move::Up(1), false);
        assert_eq!(e.cur, Pos::new(0, 2));
        e.move_to(Move::Down(1), false);
        assert_eq!(e.cur, Pos::new(1, 6), "keeps the wanted column");
    }

    #[test]
    fn indent_dedent_and_soft_backspace() {
        let mut e = ed("a\nb");
        e.select_all();
        e.indent(1);
        assert_eq!(e.text(), "    a\n    b");
        e.indent(-1);
        assert_eq!(e.text(), "a\nb");
        let mut e = ed("        x");
        e.set_cursor(Pos::new(0, 8), false);
        e.delete(Move::Left);
        assert_eq!(e.text(), "    x");
    }

    #[test]
    fn crlf_roundtrip_and_cut_line() {
        let mut e = ed("a\r\nb\r\n");
        assert_eq!(e.lines, vec!["a", "b", ""]);
        assert_eq!(e.text(), "a\r\nb\r\n");
        assert_eq!(e.cut(), "a\n");
        assert_eq!(e.text(), "b\r\n");
    }

    #[test]
    fn select_word_unicode() {
        let mut e = ed("héllo wörld");
        e.select_word(Pos::new(0, 8));
        assert_eq!(e.selected_text().unwrap(), "wörld");
    }

    #[test]
    fn search_steps_and_wraps() {
        let mut e = ed("Foo foo\nbar FOO");
        e.set_cursor(Pos::new(0, 2), false);
        e.open_search();
        e.set_query("foo".into());
        assert_eq!(e.search.as_ref().unwrap().matches.len(), 3);
        assert_eq!(e.selection(), Some((Pos::new(0, 4), Pos::new(0, 7))), "first match from the cursor");
        assert_eq!(e.match_index(), Some(2));
        e.find_step(true);
        assert_eq!(e.selection(), Some((Pos::new(1, 4), Pos::new(1, 7))));
        e.find_step(true);
        assert_eq!(e.match_index(), Some(1), "wraps to the start");
        e.find_step(false);
        assert_eq!(e.match_index(), Some(3), "wraps to the end");
        e.toggle_case();
        assert_eq!(e.search.as_ref().unwrap().matches.len(), 1);
        e.set_query("fooo".into());
        assert!(e.search.as_ref().unwrap().matches.is_empty());
    }

    #[test]
    fn search_seeds_from_selection_and_tracks_edits() {
        let mut e = ed("ab ab");
        e.set_cursor(Pos::new(0, 0), false);
        e.set_cursor(Pos::new(0, 2), true);
        e.open_search();
        assert_eq!(e.search.as_ref().unwrap().query, "ab");
        assert_eq!(e.match_index(), Some(1));
        e.set_cursor(Pos::new(0, 5), false);
        e.type_str(" ab");
        e.refresh_search();
        assert_eq!(e.search.as_ref().unwrap().matches.len(), 3);
    }

    #[test]
    fn disk_changes_reload_and_guard_save() {
        let dir = std::env::temp_dir().join(format!("pmux-editor-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("f.txt");
        std::fs::write(&p, "one\ntwo").unwrap();
        let mut e = Editor::open(&p).unwrap();
        assert!(!e.changed_on_disk());
        // Another program rewrites it (mtime moves forward).
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&p, "agent\nwrote\nthis").unwrap();
        assert!(e.changed_on_disk());
        e.reload().unwrap();
        assert_eq!(e.text(), "agent\nwrote\nthis");
        assert!(!e.modified() && !e.changed_on_disk());
        // Changed on disk while edited here: the first save refuses, the second overwrites.
        e.type_str("x");
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&p, "again").unwrap();
        assert!(e.save().is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "again");
        e.save().unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "xagent\nwrote\nthis");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn undo_redo_line_diffs_roundtrip() {
        let mut e = ed("alpha\nbeta\ngamma\ndelta\nepsilon");
        let mut states = vec![e.text()];
        let mut seed = 7u64;
        let mut rnd = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n.max(1)
        };
        for step in 0..60 {
            let l = rnd(e.lines.len());
            e.set_cursor(Pos::new(l, rnd(e.lines[l].chars().count() + 1)), false);
            match step % 5 {
                0 => e.insert("x\ny"),
                1 => e.insert("zz"),
                2 => {
                    let l2 = rnd(e.lines.len());
                    e.set_cursor(Pos::new(l2, 0), true);
                    e.delete(Move::Left);
                }
                3 => {
                    e.cut();
                }
                _ => e.indent(1),
            }
            if e.text() != *states.last().unwrap() {
                states.push(e.text());
            }
        }
        let fin = e.text();
        for want in states.iter().rev().skip(1) {
            e.undo();
            assert_eq!(e.text(), *want);
        }
        assert!(!e.modified());
        for want in states.iter().skip(1) {
            e.redo();
            assert_eq!(e.text(), *want);
        }
        assert_eq!(e.text(), fin);
        // An edit after undo drops the redo history.
        e.undo();
        e.insert("!");
        let t = e.text();
        e.redo();
        assert_eq!(e.text(), t);
    }
}
