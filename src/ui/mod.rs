//! Build one frame's draw list: sidebar, tabs, terminal grids, file explorer, status bar, menu.
//! This module holds the palette, the `Painter` and helpers shared by the surfaces; each surface
//! draws in its own submodule.
mod overlay;
mod panes;
mod settings;
mod sidebar;

use crate::app::{
    ago, is_default_branch, proj_key, subtree_end, ws_key, Action, AgentRow, App, Focus, Group, Pane, Panel, Prompt,
    PromptKind, Row, State, TabHit, Tree, TreeRow, R,
};
use crate::git::FileState;
use crate::gpu::{Inst, COLOR, MASK, RECT};
use crate::icons::{self, Icon};
use crate::text::{Fonts, Glyph};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use overlay::{finder, link_tooltip, menu, status};
use panes::{panes, tabs};
use sidebar::{files, sidebar};

type C = [f32; 4];

const fn rgb(r: u8, g: u8, b: u8) -> C {
    [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0]
}

pub const BG: C = rgb(0x1c, 0x1c, 0x20);
const SIDEBAR: C = rgb(0x15, 0x15, 0x18);
const HEADER_FOCUS: C = rgb(0x27, 0x2a, 0x33);
/// Panel headers and the tab bar: a band a step lighter than the panel below.
const BAND: C = rgb(0x22, 0x22, 0x28);
/// Hover on the band (tabs, the + button).
const BAND_HOVER: C = rgb(0x2a, 0x2a, 0x31);
const BORDER: C = rgb(0x2c, 0x2c, 0x32);
const TEXT: C = rgb(0xe4, 0xe4, 0xe7);
const MUTED: C = rgb(0x8b, 0x8b, 0x94);
const FAINT: C = rgb(0x5c, 0x5c, 0x66);
const ACCENT: C = rgb(0x5b, 0x9b, 0xff);
const HOVER: C = rgb(0x22, 0x22, 0x27);
const SELECT: C = rgb(0x26, 0x33, 0x4a);
/// Terminal selection: brighter than `SELECT`, so it shows over app backgrounds too.
const SELECT_TERM: C = rgb(0x3a, 0x4d, 0x70);
const MENU_BG: C = rgb(0x20, 0x20, 0x25);
const DANGER: C = rgb(0xf0, 0x6a, 0x6a);
/// ANSI red, as herdr colors its behind count.
const BEHIND: C = rgb(0xe0, 0x6c, 0x75);
const GUIDE: C = rgb(0x2e, 0x2e, 0x35);
const GUIDE_ACTIVE: C = rgb(0x52, 0x52, 0x5e);
/// ACCENT at 12% (premultiplied alpha).
const DRAG_TINT: C = [0x5b as f32 / 255.0 * 0.12, 0x9b as f32 / 255.0 * 0.12, 0.12, 0.12];
const CURSOR: C = rgb(0xd8, 0xd8, 0xd8);
/// Editor: the cursor's line.
const CURRENT_LINE: C = rgb(0x22, 0x22, 0x27);
/// Editor: a search match, Zed One Dark's #74ade8 at 40% (premultiplied alpha).
const MATCH: C = [0x74 as f32 / 255.0 * 0.4, 0xad as f32 / 255.0 * 0.4, 0xe8 as f32 / 255.0 * 0.4, 0.4];

const ANSI: [(u8, u8, u8); 16] = [
    (0x1c, 0x1c, 0x20),
    (0xe0, 0x6c, 0x75),
    (0x98, 0xc3, 0x79),
    (0xe5, 0xc0, 0x7b),
    (0x61, 0xaf, 0xef),
    (0xc6, 0x78, 0xdd),
    (0x56, 0xb6, 0xc2),
    (0xc8, 0xc8, 0xcc),
    (0x5c, 0x63, 0x70),
    (0xf0, 0x7f, 0x88),
    (0xb0, 0xd8, 0x8f),
    (0xf0, 0xd0, 0x8f),
    (0x7d, 0xc1, 0xff),
    (0xd7, 0x92, 0xea),
    (0x70, 0xcc, 0xd8),
    (0xff, 0xff, 0xff),
];

/// Default palette entry for xterm color index `i` (0-255, plus alacritty's named extras).
pub fn default_color(i: usize) -> Rgb {
    let (r, g, b) = match i {
        0..=15 => ANSI[i],
        16..=231 => {
            let n = i - 16;
            let v = |x: usize| if x == 0 { 0 } else { (55 + 40 * x) as u8 };
            (v(n / 36), v((n / 6) % 6), v(n % 6))
        }
        232..=255 => {
            let v = (8 + 10 * (i - 232)) as u8;
            (v, v, v)
        }
        _ if i == NamedColor::Background as usize => (0x1c, 0x1c, 0x20),
        _ if i == NamedColor::Cursor as usize => (0xd8, 0xd8, 0xd8),
        _ if i == NamedColor::DimForeground as usize => (0x9a, 0x9a, 0x9e),
        _ if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&i) => {
            let (r, g, b) = ANSI[i - NamedColor::DimBlack as usize];
            ((u16::from(r) * 2 / 3) as u8, (u16::from(g) * 2 / 3) as u8, (u16::from(b) * 2 / 3) as u8)
        }
        _ => (0xdc, 0xdc, 0xde), // foreground, bright foreground
    };
    Rgb { r, g, b }
}

fn to_c(c: Rgb) -> C {
    rgb(c.r, c.g, c.b)
}

fn state_color(s: State) -> C {
    match s {
        State::Working => rgb(0xf5, 0xa5, 0x24),
        State::Waiting | State::Error => rgb(0xef, 0x5b, 0x5b),
        State::Done => rgb(0x4c, 0xc2, 0x6a),
        State::Idle => MUTED,
    }
}

fn group_color(g: Group) -> C {
    match g {
        Group::NeedsYou => state_color(State::Waiting),
        Group::Done => state_color(State::Done),
        Group::Working => state_color(State::Working),
        Group::Idle => state_color(State::Idle),
    }
}

fn git_color(g: FileState) -> C {
    match g {
        FileState::Modified => rgb(0xe5, 0xc0, 0x7b),
        FileState::Added => rgb(0x98, 0xc3, 0x79),
        FileState::Deleted => BEHIND,
        FileState::Conflict => DANGER,
        FileState::Ignored => FAINT,
    }
}

/// A glyph to draw in a cell grid: char, style, x, baseline y, color.
type CellGlyph = (char, u8, f32, f32, C);

/// Buffers a frame is built in, kept between frames so drawing doesn't allocate them anew
/// (a full-screen terminal is thousands of entries).
#[derive(Default)]
pub struct FrameBufs {
    pub insts: Vec<Inst>,
    cells: Vec<CellGlyph>,
}

pub struct Painter<'a> {
    pub out: &'a mut Vec<Inst>,
    pub fonts: &'a mut Fonts,
    /// Scratch for a pane's glyphs, drawn after its backgrounds and cursor.
    cells: &'a mut Vec<CellGlyph>,
}

impl Painter<'_> {
    pub fn rect(&mut self, r: R, color: C) {
        if r.w <= 0.0 || r.h <= 0.0 {
            return;
        }
        self.out.push(Inst { rect: [r.x, r.y, r.w, r.h], uv: [0.0; 4], color, misc: [RECT, 0.0, 0.0, 0.0] });
    }

    fn glyph(&mut self, g: Glyph, x: f32, y: f32, color: C) {
        let rect = [x + g.left as f32, y - g.top as f32, g.uv[2], g.uv[3]];
        self.out.push(Inst { rect, uv: g.uv, color, misc: [if g.color { COLOR } else { MASK }, 0.0, 0.0, 0.0] });
    }

    /// Draw text from `r.x`, vertically centered in `r`, clipped with an ellipsis at `r.w`. Returns width drawn.
    pub fn text(&mut self, s: &str, r: R, pt: f32, color: C, bold: bool) -> f32 {
        if r.w <= 0.0 || s.is_empty() {
            return 0.0;
        }
        let sh = self.fonts.ui(s, pt, bold, false);
        let lh = self.fonts.line_h(pt);
        let base = (r.y + ((r.h - lh) / 2.0).round() + sh.ascent.round()).round();
        let x = r.x.round();
        let clip = sh.width > r.w;
        let ell = if clip { self.fonts.ui("…", pt, bold, false) } else { sh.clone() };
        let limit = if clip { r.w - ell.width } else { f32::MAX };
        let mut end = 0.0;
        for &(key, gx, gy, adv) in &sh.glyphs {
            if adv > limit {
                break;
            }
            if let Some(g) = self.fonts.glyph(key) {
                self.glyph(g, x + gx as f32, base + gy as f32, color);
            }
            end = adv;
        }
        if !clip {
            return sh.width;
        }
        for &(key, gx, gy, _) in &ell.glyphs {
            if let Some(g) = self.fonts.glyph(key) {
                self.glyph(g, x + end + gx as f32, base + gy as f32, color);
            }
        }
        end + ell.width
    }

    /// Text centered in `r` (button labels, notices).
    fn text_centered(&mut self, s: &str, r: R, pt: f32, color: C) {
        let w = self.measure(s, pt, false);
        self.text(s, R { x: r.x + (r.w - w) / 2.0, ..r }, pt, color, false);
    }

    /// Text ending at `right`, never clipped. Returns its left edge.
    fn text_right(&mut self, s: &str, right: f32, r: R, pt: f32, color: C, bold: bool) -> f32 {
        let w = self.measure(s, pt, bold);
        self.text(s, R { x: right - w, w: w + 1.0, ..r }, pt, color, bold);
        right - w
    }

    pub fn measure(&mut self, s: &str, pt: f32, bold: bool) -> f32 {
        self.fonts.ui(s, pt, bold, false).width
    }

    /// Draw an icon centered in `r`.
    fn icon(&mut self, icon: &'static Icon, r: R, color: C) {
        self.icon_pt(icon, r, color, crate::app::ICON_PT);
    }

    /// An icon at `pt` points, centered in `r`.
    fn icon_pt(&mut self, icon: &'static Icon, r: R, color: C, pt: f32) {
        let Some(g) = self.fonts.icon(icon, pt) else { return };
        let b = r.center(g.uv[2], g.uv[3]);
        self.out.push(Inst { rect: [b.x, b.y, b.w, b.h], uv: g.uv, color, misc: [MASK, 0.0, 0.0, 0.0] });
    }

    /// A rect with rounded corners.
    fn round_rect(&mut self, r: R, radius: f32, color: C) {
        if r.w <= 0.0 || r.h <= 0.0 {
            return;
        }
        self.out.push(Inst { rect: [r.x, r.y, r.w, r.h], uv: [0.0; 4], color, misc: [RECT, radius, 0.0, 0.0] });
    }

    fn dot(&mut self, cx: f32, cy: f32, d: f32, color: C) {
        let (x, y) = ((cx - d / 2.0).round(), (cy - d / 2.0).round());
        self.out.push(Inst { rect: [x, y, d, d], uv: [0.0; 4], color, misc: [RECT, d / 2.0, 0.0, 0.0] });
    }

    /// A pane's state, `d` across, centred on (cx, cy). The shape tells states apart without their
    /// color: a dot, a ring when idle (cut out of `bg`), a square on error, so it doesn't read as
    /// waiting.
    fn state_mark(&mut self, cx: f32, cy: f32, d: f32, s: State, bg: C) {
        let color = state_color(s);
        match s {
            State::Error => {
                let w = (d * 0.9).round();
                let (x, y) = ((cx - w / 2.0).round(), (cy - w / 2.0).round());
                self.round_rect(R { x, y, w, h: w }, (w * 0.2).round(), color);
            }
            State::Idle => {
                self.dot(cx, cy, d, color);
                self.dot(cx, cy, d - 2.0 * (d / 4.5).round().max(1.0), bg);
            }
            _ => self.dot(cx, cy, d, color),
        }
    }

    /// A 1px outline inside `r`.
    fn outline(&mut self, r: R, t: f32, color: C) {
        self.rect(R { h: t, ..r }, color);
        self.rect(R { y: r.y + r.h - t, h: t, ..r }, color);
        self.rect(R { w: t, ..r }, color);
        self.rect(R { x: r.x + r.w - t, w: t, ..r }, color);
    }
}

/// Build the frame into `bufs.insts` (replacing what was there).
pub fn frame(app: &App, fonts: &mut Fonts, bufs: &mut FrameBufs) {
    bufs.insts.clear();
    let mut p = Painter { out: &mut bufs.insts, fonts, cells: &mut bufs.cells };
    if app.show_sidebar {
        sidebar(app, &mut p);
    }
    panes(app, &mut p);
    tabs(app, &mut p);
    files(app, &mut p);
    status(app, &mut p);
    finder(app, &mut p);
    menu(app, &mut p);
    link_tooltip(app, &mut p);
}

/// Panel background and its border on the side facing the panes.
fn panel(app: &App, p: &mut Painter, r: R, border_right: bool) {
    let line = app.hairline();
    p.rect(r, SIDEBAR);
    p.rect(R { x: if border_right { r.x + r.w - line } else { r.x }, w: line, ..r }, BORDER);
}

/// Panel title header: a raised band with an uppercase, letter-spaced title and a bottom border
/// like the tab bar's. The band is tinted while the panel has keyboard focus.
fn panel_header(app: &App, p: &mut Painter, r: R, title: &str, focused: bool) {
    if r.h <= 0.0 {
        return;
    }
    let line = app.hairline();
    p.rect(R { h: r.h - line, ..r }, if focused { HEADER_FOCUS } else { BAND });
    p.rect(R { y: r.y + r.h - line, h: line, ..r }, BORDER);
    let pad = app.px(12.0);
    let (end, track) = (r.x + r.w - pad, app.px(1.2));
    let color = if focused { TEXT } else { MUTED };
    let mut x = r.x + pad;
    let mut buf = [0u8; 4];
    for ch in title.chars().flat_map(char::to_uppercase) {
        if x >= end {
            break;
        }
        x += p.text(ch.encode_utf8(&mut buf), R { x, w: end - x, h: r.h - line, ..r }, 10.5, color, true) + track;
    }
}

/// A one-line field's contents: `text` from 8px in (`hint`, faint, while it's empty), then the
/// caret when `caret` is set: that far in from the field's top and bottom.
fn field_text(app: &App, p: &mut Painter, f: R, text: &str, hint: &str, caret: Option<f32>) {
    let tx = f.x + app.px(8.0);
    let tr = R { x: tx, w: f.w - app.px(16.0), ..f };
    let w = if text.is_empty() {
        p.text(hint, tr, 13.0, FAINT, false).min(0.0)
    } else {
        p.text(text, tr, 13.0, TEXT, false)
    };
    if let Some(inset) = caret {
        let x = (tx + w).min(f.x + f.w - app.px(6.0));
        p.rect(R { x, y: f.y + inset, w: app.px(1.5), h: f.h - 2.0 * inset }, TEXT);
    }
}

/// Row highlight, strongest first: selected in the focused panel, current (open / selected
/// elsewhere), hovered.
fn row_bg(selected: bool, current: bool, hover: bool) -> Option<C> {
    if selected {
        Some(SELECT)
    } else if current {
        Some(HEADER_FOCUS)
    } else if hover {
        Some(HOVER)
    } else {
        None
    }
}

/// A prompt's selection and caret, for its text drawn at `x` in `r` (`pt`, regular weight).
fn prompt_caret(app: &App, p: &mut Painter, pr: &Prompt, x: f32, r: R, pt: f32, max_x: f32) {
    let at = |p: &mut Painter, i: usize| (x + p.measure(&pr.input[..i], pt, false)).min(max_x);
    let (y, h) = (r.y + app.px(4.0), r.h - app.px(8.0));
    if let Some((a, b)) = pr.selection() {
        let (xa, xb) = (at(p, a), at(p, b));
        p.rect(R { x: xa, y, w: xb - xa, h }, SELECT_TERM);
    }
    let cx = (at(p, pr.cursor) + app.px(if pr.cursor == 0 { 0.0 } else { 1.0 })).min(max_x - app.px(2.0));
    p.rect(R { x: cx, y, w: app.px(1.5), h }, TEXT);
}

/// What a tree row shows. Folders show open/closed folder icons; there are no chevrons.
struct RowLook {
    icon: &'static Icon,
    icon_color: C,
    label: String,
    label_color: C,
    bold: bool,
    /// The label is clipped here (right-aligned extras sit after it).
    label_end: f32,
}

/// Draw a tree panel (sidebar or explorer), in passes: row backgrounds, indent guides, rows.
/// `levels[i]` is row i's nesting; `bg(i)` its highlight; `active(parent)` whether a guide is
/// highlighted. `row` draws a row's right-aligned extras and says what the row shows.
fn draw_tree(
    app: &App,
    p: &mut Painter,
    tree: Tree,
    levels: &[usize],
    bg: impl Fn(usize) -> Option<C>,
    active: impl Fn(usize) -> bool,
    mut row: impl FnMut(&mut Painter, usize, &TreeRow) -> RowLook,
) {
    for i in tree.visible() {
        if let Some(c) = bg(i) {
            p.rect(tree.row(levels[i], i).bg, c);
        }
    }

    // Indent guides, one pass: a stack of parents; a parent's guide runs through its icon slot
    // and ends at the first row not nested in it.
    let vis = tree.visible();
    let guide = |p: &mut Painter, start: usize, stop: usize| {
        if stop <= start + 1 || stop <= vis.start || start >= vis.end {
            return;
        }
        let slot = tree.row(levels[start], start).icon;
        let x = (slot.x + slot.w / 2.0).floor();
        let y0 = (tree.y(start + 1) + app.px(2.0)).max(tree.area.y);
        let y1 = (tree.y(stop) - app.px(2.0)).min(tree.area.y + tree.area.h);
        if y1 > y0 {
            p.rect(R { x, y: y0, w: app.hairline(), h: y1 - y0 }, if active(start) { GUIDE_ACTIVE } else { GUIDE });
        }
    };
    let mut stack: Vec<usize> = Vec::new();
    for (i, lv) in levels.iter().enumerate() {
        while let Some(s) = stack.pop_if(|s| levels[*s] >= *lv) {
            guide(p, s, i);
        }
        stack.push(i);
    }
    while let Some(s) = stack.pop() {
        guide(p, s, levels.len());
    }

    for i in tree.visible() {
        let t = tree.row(levels[i], i);
        let look = row(p, i, &t);
        p.icon(look.icon, t.icon, look.icon_color);
        p.text(&look.label, R { x: t.text_x, w: look.label_end - t.text_x, ..t.bg }, 13.0, look.label_color, look.bold);
    }
}

/// The pane's agent icon (its mark, in its color) at `x`, vertically centred in `r`.
/// Returns the width it took, gap included; 0 when the agent has no icon.
fn agent_icon(app: &App, p: &mut Painter, pn: &Pane, x: f32, r: R) -> f32 {
    let Some((icon, [cr, cg, cb])) = pn.agent.and_then(icons::agent) else { return 0.0 };
    let pt = 13.0;
    let w = app.px(pt);
    p.icon_pt(icon, R { x, w, ..r }, rgb(cr, cg, cb), pt);
    w + app.px(6.0)
}

/// Draw `s` from `r.x` with the chars at `hits` (char indices, offset by `from`) in ACCENT.
/// Returns the width drawn.
fn highlighted(p: &mut Painter, s: &str, from: usize, hits: &[usize], r: R, pt: f32, color: C) -> f32 {
    let mut x = r.x;
    let mut run = String::new();
    let mut run_hit = false;
    let flush = |p: &mut Painter, run: &mut String, hit: bool, x: &mut f32| {
        if !run.is_empty() {
            *x += p.text(
                run,
                R { x: *x, w: (r.x + r.w - *x).max(0.0), ..r },
                pt,
                if hit { ACCENT } else { color },
                false,
            );
            run.clear();
        }
    };
    for (i, c) in s.chars().enumerate() {
        let hit = hits.contains(&(from + i));
        if hit != run_hit {
            flush(p, &mut run, run_hit, &mut x);
            run_hit = hit;
        }
        run.push(c);
    }
    flush(p, &mut run, run_hit, &mut x);
    x - r.x
}
