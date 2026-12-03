//! The git panel (uncommitted changes, staging checkboxes, commit box) and the Uncommitted
//! Changes tab (their diffs), drawn as Zed draws them.
use super::*;
use crate::app::{DRow, DiffTab, GitHit, GitRow};
use crate::changes::{Kind, LineKind, Staged};

const ADDED: C = rgb(0x98, 0xc3, 0x79);
const REMOVED: C = rgb(0xe0, 0x6c, 0x75);
const RENAMED: C = rgb(0x61, 0xaf, 0xef);

fn kind_color(k: Kind) -> C {
    match k {
        Kind::Conflict => th().danger,
        Kind::Modified => git_color(FileState::Modified),
        Kind::Added | Kind::Untracked => ADDED,
        Kind::Deleted => REMOVED,
        Kind::Renamed => RENAMED,
    }
}

/// `c` at `a` opacity, premultiplied (as the renderer blends).
fn tint(c: C, a: f32) -> C {
    [c[0] * a, c[1] * a, c[2] * a, a]
}

/// A staging checkbox: empty, ticked, or a dash when part of it is staged.
fn checkbox(app: &App, p: &mut Painter, r: R, st: Staged, hover: bool, bg: C) {
    let rad = app.px(3.0);
    match st {
        Staged::No => {
            p.round_rect(r, rad, if hover { th().muted } else { th().faint });
            p.round_rect(r.inset(app.hairline()), (rad - 1.0).max(0.0), bg);
        }
        Staged::Yes | Staged::Partly => {
            p.round_rect(r, rad, th().accent);
            let icon = if st == Staged::Yes { &icons::CHECK } else { &icons::MINUS };
            p.icon_pt(icon, r, th().on_accent, 11.0);
        }
    }
}

/// The git panel, in the explorer's place on the right.
pub(super) fn git_panel(app: &App, p: &mut Painter) {
    let area = app.git_rect();
    if area.w <= 0.0 || area.h <= 0.0 {
        return;
    }
    panel(app, p, area, false);
    let g = &app.git;
    let focused = app.focus == Focus::Git;
    let header = app.git_header();
    let count = g.changes.as_ref().map_or(0, |c| c.entries.len());
    let title = match count {
        0 => "Git".to_string(),
        1 => "1 Change".to_string(),
        n => format!("{n} Changes"),
    };
    panel_header(app, p, header, &title, focused);
    let b = app.git_stage_all_rect();
    if b.w > 0.0 {
        let all = g.changes.as_ref().is_some_and(|c| c.entries.iter().all(|e| e.staged == Staged::Yes));
        let on = g.hover == Some(GitHit::StageAll);
        if on {
            p.round_rect(b, app.px(4.0), th().band_hover);
        }
        p.text_centered(
            if all { "Unstage All" } else { "Stage All" },
            b,
            12.0,
            if on { th().text } else { th().muted },
        );
    }

    let rows = g.rows();
    let tree = app.git_tree(rows.len());
    let note = |p: &mut Painter, s: &str| {
        let r = R { y: tree.area.y + app.px(8.0), h: tree.row_h(), ..tree.area };
        p.text(s, R { x: r.x + app.px(12.0), w: (r.w - app.px(24.0)).max(0.0), ..r }, 12.0, th().faint, false);
    };
    let Some(ch) = g.changes.as_ref() else {
        note(p, if g.loaded { "Not in a git repository" } else { "Reading changes…" });
        return;
    };
    if ch.entries.is_empty() {
        note(p, "No changes");
    }
    for i in tree.visible() {
        let t = tree.row(0, i);
        let r = t.bg;
        let selected = i == g.sel;
        let hover = matches!(g.hover, Some(GitHit::Row(j) | GitHit::Check(j)) if j == i);
        let bg = row_bg(selected && focused && !g.typing, selected, hover);
        if let Some(c) = bg {
            p.rect(r, c);
        }
        let cb = app.git_check_rect(&t);
        let st = g.staged_of(rows[i]);
        checkbox(app, p, cb, st, g.hover == Some(GitHit::Check(i)), bg.unwrap_or(th().sidebar));
        let right = cb.x - app.px(8.0);
        match rows[i] {
            GitRow::Section(s) => {
                let folded = g.folded.contains(&s);
                let chev = if folded { &icons::CHEVRON_RIGHT } else { &icons::CHEVRON_DOWN };
                p.icon(chev, t.icon, if hover { th().text } else { th().muted });
                let x = t.text_x;
                let n = g.entries_of(rows[i]).len();
                let w = p.text(s.label(), R { x, w: (right - x).max(0.0), ..r }, 11.5, th().muted, true);
                p.text(&n.to_string(), R { x: x + w + app.px(6.0), w: app.px(60.0), ..r }, 11.5, th().faint, false);
            }
            GitRow::File(k) => {
                let e = &ch.entries[k];
                let (dir, name) = e.split();
                let x = t.text_x;
                let end = p.text_right(e.kind.letter(), right, r, 11.5, kind_color(e.kind), true) - app.px(8.0);
                let w = p.text(name, R { x, w: (end - x).max(0.0), ..r }, 13.0, kind_color(e.kind), false);
                if e.kind == Kind::Deleted {
                    let y = (r.y + r.h / 2.0).round();
                    p.rect(R { x, y, w, h: app.hairline() }, kind_color(e.kind));
                }
                let dx = x + w + app.px(6.0);
                if !dir.is_empty() && dx < end {
                    p.text(dir, R { x: dx, w: end - dx, ..r }, 12.0, th().faint, false);
                }
            }
        }
    }

    // Commit box: message, then branch and the Commit button.
    let a = app.git_commit_area();
    if a.h <= 0.0 {
        return;
    }
    let line = app.hairline();
    p.rect(R { h: line, ..a }, th().border);
    let m = app.git_msg_rect();
    let typing = focused && g.typing;
    p.round_rect(m, app.px(4.0), if typing { th().accent } else { th().border });
    p.round_rect(m.inset(line), app.px(4.0) - line, th().bg);
    let lh = app.git_msg_line_h();
    let inner =
        R { x: m.x + app.px(8.0), y: m.y + app.px(4.0), w: (m.w - app.px(16.0)).max(0.0), h: m.h - app.px(8.0) };
    let msg = g.msg();
    if msg.is_empty() {
        p.text("Commit message", R { h: lh, ..inner }, 13.0, th().faint, false);
        if typing {
            p.rect(R { x: inner.x, y: inner.y + app.px(2.0), w: app.px(1.5), h: lh - app.px(4.0) }, th().text);
        }
    } else {
        let lines: Vec<&str> = msg.split('\n').collect();
        let fit = ((inner.h / lh).floor() as usize).max(1);
        let from = lines.len().saturating_sub(fit);
        for (k, l) in lines[from..].iter().enumerate() {
            let y = inner.y + k as f32 * lh;
            let w = p.text(l, R { y, h: lh, ..inner }, 13.0, th().text, false);
            if typing && from + k == lines.len() - 1 {
                let cx = (inner.x + w + app.px(1.0)).min(inner.x + inner.w);
                p.rect(R { x: cx, y: y + app.px(2.0), w: app.px(1.5), h: lh - app.px(4.0) }, th().text);
            }
        }
    }
    let btn = app.git_commit_rect();
    let staged = ch.staged_count();
    let tracked = ch.entries.iter().any(|e| e.kind != Kind::Untracked);
    let can = (staged > 0 || tracked) && !msg.trim().is_empty() && !g.working;
    let on = g.hover == Some(GitHit::Commit);
    let label = if g.working {
        "Committing…"
    } else if staged > 0 || !tracked {
        "Commit"
    } else {
        "Commit Tracked"
    };
    let bw = (p.measure(label, 12.0, false) + app.px(24.0)).max(btn.w);
    let btn = R { x: btn.x + btn.w - bw, w: bw, ..btn };
    let (bg, fg) = if can {
        (if on { th().accent } else { tint(th().accent, 0.85) }, th().on_accent)
    } else {
        (if on { th().band_hover } else { th().band }, th().muted)
    };
    p.round_rect(btn, app.px(4.0), bg);
    p.text_centered(label, btn, 12.0, fg);
    // Branch, with how far it is from its upstream.
    let bx = m.x;
    let icon = R { x: bx, w: app.px(14.0), ..btn };
    p.icon(&icons::BRANCH, icon, th().muted);
    let mut label = ch.branch.clone();
    if ch.ahead > 0 {
        label.push_str(&format!(" \u{2191}{}", ch.ahead));
    }
    if ch.behind > 0 {
        label.push_str(&format!(" \u{2193}{}", ch.behind));
    }
    let tx = icon.x + icon.w + app.px(6.0);
    p.text(&label, R { x: tx, w: (btn.x - app.px(8.0) - tx).max(0.0), ..btn }, 12.0, th().muted, false);
}

/// The Uncommitted Changes tab.
pub(super) fn diff_tab(app: &App, p: &mut Painter, d: &DiffTab, body: R, focus: bool) {
    let g = app.diff_geom(body);
    let msg = |p: &mut Painter, s: &str| {
        let r = R { y: body.y + body.h / 2.0 - app.px(10.0), h: app.px(20.0), ..body };
        p.text_centered(s, r, 13.0, th().muted);
    };
    if !d.loaded {
        return msg(p, "Reading changes…");
    }
    if d.files.is_empty() {
        return msg(p, if d.top.is_some() { "No uncommitted changes" } else { "Not in a git repository" });
    }
    let (cw, ch) = (app.cell_w, app.cell_h);
    let base = p.fonts.baseline;
    let mut glyphs = std::mem::take(p.cells);
    glyphs.clear();
    let line = app.hairline();
    let tx0 = g.list.x + g.gutter + cw;
    let cols = ((g.list.x + g.list.w - tx0) / cw).floor().max(0.0) as usize;
    let staged_of = |i: usize| {
        let f = &d.files[i];
        app.git.changes.as_ref().and_then(|c| c.entry(&f.entry.path)).map_or(f.entry.staged, |e| e.staged)
    };
    for (k, row) in d.rows.iter().enumerate().skip(d.nav.top).take(g.rows() + 1) {
        let y = g.list.y + (k - d.nav.top) as f32 * g.row_h;
        if y >= g.list.y + g.list.h {
            break;
        }
        let r = R { y, h: g.row_h, ..g.list };
        let sel = k == d.nav.sel;
        match *row {
            DRow::Blank => {}
            DRow::File(i) => {
                let f = &d.files[i];
                p.rect(r, th().band);
                p.rect(R { h: line, ..r }, th().border);
                p.rect(R { y: r.y + r.h - line, h: line, ..r }, th().border);
                if sel {
                    p.rect(r, if focus { th().select } else { th().hover });
                }
                let cb = app.diff_check_rect(&g, y);
                checkbox(app, p, cb, staged_of(i), false, th().band);
                let ic = R { x: cb.x + cb.w + app.px(8.0), w: app.px(14.0), ..r };
                let (dir, name) = f.entry.split();
                p.icon(icons::files::for_name(name), ic, th().muted);
                let x = ic.x + ic.w + app.px(6.0);
                let mut end = r.x + r.w - app.px(10.0);
                if f.removed > 0 {
                    end = p.text_right(&format!("\u{2212}{}", f.removed), end, r, 11.5, REMOVED, false) - app.px(6.0);
                }
                if f.added > 0 {
                    end = p.text_right(&format!("+{}", f.added), end, r, 11.5, ADDED, false) - app.px(6.0);
                }
                let c = kind_color(f.entry.kind);
                let mut label = name.to_string();
                if let Some(from) = &f.entry.from {
                    label = format!("{from} \u{2192} {name}");
                }
                let w = p.text(&label, R { x, w: (end - x).max(0.0), ..r }, 12.5, c, true);
                let dx = x + w + app.px(8.0);
                if !dir.is_empty() && f.entry.from.is_none() && dx < end {
                    p.text(dir, R { x: dx, w: end - dx, ..r }, 12.0, th().muted, false);
                }
            }
            DRow::Note(i) => {
                if sel {
                    p.rect(r, if focus { th().select } else { th().hover });
                }
                let s = d.files[i].note.as_deref().unwrap_or("");
                p.text(s, R { x: tx0, w: (r.x + r.w - tx0).max(0.0), ..r }, 12.0, th().faint, false);
            }
            DRow::Gap(_) => {
                let my = (r.y + r.h / 2.0).round();
                p.rect(R { x: r.x, y: my, w: r.w, h: line }, th().guide);
                p.text_centered("\u{22ef}", R { x: r.x, w: g.gutter, ..r }, 12.0, th().faint);
                if sel {
                    p.rect(r, if focus { th().select } else { th().hover });
                }
            }
            DRow::Line(..) => {
                let Some(l) = d.line(*row) else { continue };
                let mark = match l.kind {
                    LineKind::Add => Some(ADDED),
                    LineKind::Del => Some(REMOVED),
                    LineKind::Context => None,
                };
                if let Some(c) = mark {
                    p.rect(r, tint(c, 0.13));
                    p.rect(R { w: app.px(3.0), ..r }, c);
                }
                if sel {
                    p.rect(r, if focus { th().select } else { th().current_line });
                }
                let ty = y + ((g.row_h - ch) / 2.0).round();
                if let Some(n) = l.new.or(l.old) {
                    let num = n.to_string();
                    let nx = r.x + g.gutter - (num.len() as f32) * cw;
                    let c = if l.kind == LineKind::Del {
                        tint(REMOVED, 0.7)
                    } else if sel {
                        th().muted
                    } else {
                        th().faint
                    };
                    for (j, c2) in num.chars().enumerate() {
                        glyphs.push((c2, 0, nx + j as f32 * cw, ty + base, c));
                    }
                }
                let fg = if l.kind == LineKind::Context { th().muted } else { th().text };
                let mut x = 0usize;
                for c in l.text.chars() {
                    let w = if c == '\t' { crate::editor::TAB - x % crate::editor::TAB } else { 1 };
                    if x + w > cols {
                        break;
                    }
                    if c != ' ' && c != '\t' {
                        glyphs.push((c, 0, tx0 + x as f32 * cw, ty + base, fg));
                    }
                    x += w;
                }
            }
        }
    }
    for &(c, style, x, y, fg) in &glyphs {
        if let Some((gl, gx, gy)) = p.fonts.cell(c, style) {
            p.glyph(gl, x + gx as f32, y + gy as f32, fg);
        }
    }
    *p.cells = glyphs;
}
