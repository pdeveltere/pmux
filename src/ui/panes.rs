//! The pane area: tab strip, terminal grids, editors, project search. The settings tab is in `settings`.
use super::*;

/// Shell titles are usually `user@host:~/dir`: the dir is the useful part.
fn short_title(label: String) -> String {
    match label.split_once(':') {
        Some((uh, rest)) if uh.contains('@') && !uh.contains(' ') && !rest.is_empty() => rest.trim().to_string(),
        _ => label,
    }
}

/// Tab strip over the panes: one tab per pane group, labelled by its focused pane, + at the end.
pub(super) fn tabs(app: &App, p: &mut Painter) {
    let bar = app.tab_bar();
    let Some(v) = app.current_view() else { return };
    if bar.h <= 0.0 {
        return;
    }
    let line = app.hairline();
    p.rect(bar, BAND);
    p.rect(R { y: bar.y + bar.h - line, h: line, ..bar }, BORDER);
    let (rects, plus) = app.tab_rects();
    for (i, (t, (r, close))) in v.tabs.iter().zip(rects).enumerate() {
        let shown = i == v.tab;
        let hover = app.tab_hover.and_then(TabHit::tab) == Some(i);
        if shown {
            // The shown tab joins the pane area: pane background, no bottom border, accent on top.
            p.rect(r, BG);
            p.rect(R { h: app.px(2.0), ..r }, ACCENT);
        } else if hover {
            p.rect(R { h: r.h - line, ..r }, BAND_HOVER);
        }
        p.rect(R { x: r.x + r.w - line, w: line, h: r.h - if shown { 0.0 } else { line }, ..r }, BORDER);
        let fp = t.panes.get(t.focus).and_then(|id| app.panes.get(id));
        let mut label = fp.map(|pn| short_title(pn.label())).unwrap_or_default();
        if fp.and_then(|pn| pn.editor.as_ref()).is_some_and(crate::editor::Editor::modified) {
            label.push_str(" ●");
        }
        let mut x = r.x + app.px(12.0);
        if let Some(pn) = fp {
            x += agent_icon(app, p, pn, x, r);
        }
        let mut right = if hover || shown { close.x - app.px(4.0) } else { r.x + r.w - app.px(10.0) };
        // The most urgent state of the tab's panes, just left of the × (where it stays when the × is
        // hidden). Idle panes, like plain shells, show none, as in the workspaces tree.
        if let Some(st) = t.panes.iter().filter_map(|id| app.panes.get(id)?.state()).filter(|s| *s != State::Idle).max()
        {
            let d = app.px(7.0);
            let cx = close.x - app.px(4.0) - d / 2.0;
            p.state_mark(cx, r.y + r.h / 2.0, d, st, if shown { BG } else { BAND });
            right = cx - d / 2.0 - app.px(6.0);
        }
        // Split tab: pane count at the right end.
        if t.panes.len() > 1 {
            let n = t.panes.len().to_string();
            let nw = p.measure(&n, 11.0, false) + app.px(10.0);
            let nr = R { x: right - nw, w: nw, ..r.center(nw, app.px(16.0)) };
            p.rect(nr, BORDER);
            p.text(&n, R { x: nr.x + app.px(5.0), ..nr }, 11.0, MUTED, false);
            right = nr.x - app.px(6.0);
        }
        p.text(&label, R { x, w: (right - x).max(0.0), ..r }, 12.0, if shown { TEXT } else { MUTED }, false);
        if hover || shown {
            let on = app.tab_hover == Some(TabHit::Close(i));
            if on {
                p.rect(close, BORDER);
            }
            p.text_centered("×", close, 13.0, if on { TEXT } else { FAINT });
        }
    }
    let on = app.tab_hover == Some(TabHit::New);
    if on {
        p.rect(plus, BAND_HOVER);
    }
    p.text_centered("+", plus, 15.0, if on { TEXT } else { MUTED });
}

pub(super) fn panes(app: &App, p: &mut Painter) {
    let area = app.pane_area();
    let layout = app.layout();
    if layout.is_empty() {
        let msg =
            if app.current.is_some() { "No panes. Press ⌘D to open one." } else { "Pick a worktree in the sidebar." };
        p.text_centered(msg, R { y: area.y + area.h / 2.0 - app.px(10.0), h: app.px(20.0), ..area }, 13.0, MUTED);
        return;
    }
    let focused = app.focused().filter(|_| app.focus == Focus::Panes && app.prompt.is_none() && app.finder.is_none());
    let sep = app.hairline();
    for (i, pr) in layout.iter().enumerate() {
        let pane = &app.panes[&pr.id];
        let is_focus = Some(pr.id) == focused;
        if i > 0 {
            p.rect(R { x: pr.column.x - sep, w: sep, ..area }, BORDER);
        }
        // No header: with several panes, a thin accent line marks the focused one.
        if is_focus && layout.len() > 1 {
            p.rect(R { h: app.px(2.0), ..pr.column }, ACCENT);
        }
        if let Some(ed) = &pane.editor {
            editor(app, p, ed, pr.body, is_focus);
            continue;
        }
        if let Some(s) = &pane.search {
            project_search(app, p, s, pr.body, is_focus);
            continue;
        }
        if let Some(t) = &pane.settings {
            super::settings::settings(app, p, t, pr.body, is_focus);
            continue;
        }
        // Scrolled back: small badge in the top-right corner.
        let off = pane.vt.display_offset();
        if off > 0 {
            let s = format!("↑ {off}");
            let w = p.measure(&s, 11.0, false) + app.px(14.0);
            let b = R { x: pr.body.x + pr.body.w - w, y: pr.body.y, w, h: app.px(20.0) };
            p.rect(b, SELECT);
            p.text(&s, R { x: b.x + app.px(7.0), ..b }, 11.0, TEXT, false);
        }
        grid(app, p, pane, pr.body, is_focus);
        if let Some(f) = &pane.find {
            let bar = R { h: app.px(crate::app::SEARCH_BAR_H).min(pr.body.h), ..pr.body };
            let count = match f.count {
                None => String::new(),
                Some((_, 0)) => "No results".into(),
                Some((i, n)) => format!("{i}/{n}"),
            };
            let none = matches!(f.count, Some((_, 0)));
            search_bar(app, p, &f.query, f.case, is_focus, none, &count, bar);
        }
    }
}

fn resolve(term: &alacritty_terminal::Term<crate::term::Listener>, c: Color) -> C {
    let indexed = |i: usize| to_c(term.colors()[i].unwrap_or_else(|| default_color(i)));
    match c {
        Color::Spec(rgb) => to_c(rgb),
        Color::Indexed(i) => indexed(i as usize),
        Color::Named(n) => indexed(n as usize),
    }
}

fn grid(app: &App, p: &mut Painter, pane: &Pane, body: R, focus: bool) {
    let term = &pane.vt.term;
    let g = term.grid();
    let (cw, ch) = (app.cell_w, app.cell_h);
    let base = p.fonts.baseline;
    let off = g.display_offset() as i32;
    let lines = g.screen_lines().min(pane.rows);
    let cols = g.columns().min(pane.cols);
    let default_bg = resolve(term, Color::Named(NamedColor::Background));
    let mode = *term.mode();
    let cur = g.cursor.point;
    let show_cursor = mode.contains(TermMode::SHOW_CURSOR) && off == 0;
    let thin = app.scale.max(1.0);
    let sel = term.selection.as_ref().and_then(|s| s.to_range(term));
    let mut glyphs = std::mem::take(p.cells);
    glyphs.clear();
    for l in 0..lines {
        let row = &g[Line(l as i32 - off)];
        let y = body.y + l as f32 * ch;
        // Background runs.
        let mut run: Option<(usize, C)> = None;
        for c in 0..=cols {
            let bg = (c < cols).then(|| {
                let cell = &row[Column(c)];
                resolve(term, if cell.flags.contains(Flags::INVERSE) { cell.fg } else { cell.bg })
            });
            let same = matches!((&run, &bg), (Some((_, a)), Some(b)) if a == b);
            if !same {
                if let Some((start, col)) = run.take().filter(|(_, col)| *col != default_bg) {
                    p.rect(R { x: body.x + start as f32 * cw, y, w: (c - start) as f32 * cw, h: ch }, col);
                }
                run = bg.map(|b| (c, b));
            }
        }
        // Find (⌘F): every match on the row.
        if let Some(f) = pane.find.as_ref().filter(|f| !f.query.is_empty()) {
            for (a, n) in f.on_row(term, Line(l as i32 - off)) {
                p.rect(R { x: body.x + a as f32 * cw, y, w: n as f32 * cw, h: ch }, MATCH);
            }
        }
        // Selection: one run per line over the selected cells.
        if let Some(sel) = &sel {
            let line = Line(l as i32 - off);
            let inside = |c: usize| sel.contains(alacritty_terminal::index::Point::new(line, Column(c)));
            if let Some(a) = (0..cols).find(|&c| inside(c)) {
                let b = (a..cols).take_while(|&c| inside(c)).last().unwrap_or(a) + 1;
                p.rect(R { x: body.x + a as f32 * cw, y, w: (b - a) as f32 * cw, h: ch }, SELECT_TERM);
            }
        }
        for c in 0..cols {
            let cell = &row[Column(c)];
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::HIDDEN) {
                continue;
            }
            let mut fg = resolve(term, if cell.flags.contains(Flags::INVERSE) { cell.bg } else { cell.fg });
            if cell.flags.contains(Flags::DIM) {
                fg = [fg[0] * 0.66, fg[1] * 0.66, fg[2] * 0.66, 1.0];
            }
            let x = body.x + c as f32 * cw;
            if cell.flags.intersects(Flags::ALL_UNDERLINES) {
                p.rect(R { x, y: y + base + app.px(2.0), w: cw, h: thin }, fg);
            }
            if cell.flags.contains(Flags::STRIKEOUT) {
                p.rect(R { x, y: y + (ch / 2.0).round(), w: cw, h: thin }, fg);
            }
            if cell.c != ' ' && cell.c != '\t' {
                let style =
                    u8::from(cell.flags.contains(Flags::BOLD)) | u8::from(cell.flags.contains(Flags::ITALIC)) << 1;
                glyphs.push((cell.c, style, x, y + base, fg));
            }
        }
    }
    // Cursor sits between backgrounds and text: a block when focused, an outline otherwise.
    let cur_l = cur.line.0;
    let mut cursor_cell = None;
    if show_cursor && cur_l >= 0 && (cur_l as usize) < lines && cur.column.0 < cols {
        let r = R { x: body.x + cur.column.0 as f32 * cw, y: body.y + cur_l as f32 * ch, w: cw, h: ch };
        if focus {
            p.rect(r, CURSOR);
            cursor_cell = Some((r.x, r.y + base));
        } else {
            p.outline(r, thin, FAINT);
        }
    }
    for &(c, style, x, y, fg) in &glyphs {
        let fg = if cursor_cell == Some((x, y)) { BG } else { fg };
        if let Some((gl, gx, gy)) = p.fonts.cell(c, style) {
            p.glyph(gl, x + gx as f32, y + gy as f32, fg);
        }
    }
    *p.cells = glyphs;
}

/// Color and font style (bit 0 bold, bit 1 italic) for a highlight, after Zed's One Dark.
fn syntax_style(k: u8) -> (C, u8) {
    let name = crate::syntax::NAMES[k as usize];
    let c = match name {
        "keyword" => rgb(0xb4, 0x77, 0xcf),
        "string" | "text.literal" | "markup.raw" => rgb(0xa1, 0xc1, 0x81),
        "string.escape" => rgb(0x87, 0x8e, 0x98),
        "string.special" | "number" | "boolean" | "constant" | "constant.builtin" | "variable.builtin" => {
            rgb(0xbf, 0x95, 0x6a)
        }
        "comment" | "comment.doc" => rgb(0x5d, 0x63, 0x6f),
        "function" | "function.builtin" | "function.macro" | "function.method" | "constructor" | "attribute"
        | "tag" | "label" => rgb(0x73, 0xad, 0xe9),
        "type" | "type.builtin" | "operator" | "module" | "text.uri" | "markup.link" | "text.reference" => {
            rgb(0x6e, 0xb4, 0xbf)
        }
        "property" | "text.title" | "markup.heading" => rgb(0xd0, 0x72, 0x77),
        "punctuation" | "punctuation.bracket" | "punctuation.delimiter" | "punctuation.special" => {
            rgb(0xb2, 0xb9, 0xc6)
        }
        "escape" => rgb(0x87, 0x8e, 0x98),
        _ => TEXT,
    };
    let style = match name {
        "text.title" | "markup.heading" | "text.strong" | "markup.bold" => 1,
        "text.emphasis" | "markup.italic" => 2,
        _ => 0,
    };
    (c, style)
}

/// An editor pane: line numbers, current-line highlight, selection, text, bar cursor.
fn editor(app: &App, p: &mut Painter, ed: &crate::editor::Editor, body: R, focus: bool) {
    use crate::editor::Pos;
    let g = app.editor_geom(body, ed);
    let (cw, ch) = (app.cell_w, app.cell_h);
    let base = p.fonts.baseline;
    let sel = ed.selection();
    let matches = ed.search.as_ref().map_or(&[][..], |s| &s.matches[..]);
    let end = (ed.top + g.rows + 1).min(ed.lines.len());
    let mut glyphs = std::mem::take(p.cells);
    glyphs.clear();
    for l in ed.top..end {
        let y = g.text.y + (l - ed.top) as f32 * ch;
        if y >= body.y + body.h {
            break;
        }
        let here = l == ed.cur.line;
        if here && sel.is_none() {
            p.rect(R { y, h: ch, w: g.gutter.w + g.text.w, ..g.gutter }, CURRENT_LINE);
        }
        // Search matches on this line (the selected one shows as the selection).
        let first = matches.partition_point(|(a, _)| a.line < l);
        for (a, b) in matches[first..].iter().take_while(|(a, _)| a.line == l) {
            let (x0, x1) = (ed.x_of(*a), ed.x_of(*b));
            let (x0, x1) = (x0.max(ed.left) - ed.left, x1.saturating_sub(ed.left).min(g.cols));
            if x1 > x0 {
                p.rect(R { x: g.text.x + x0 as f32 * cw, y, w: (x1 - x0) as f32 * cw, h: ch }, MATCH);
            }
        }
        // Selection on this line: [a, b) in display cells, plus one cell for the newline.
        if let Some((a, b)) = sel.filter(|(a, b)| (a.line..=b.line).contains(&l)) {
            let x0 = if l == a.line { ed.x_of(a) } else { 0 };
            let x1 = if l == b.line { ed.x_of(b) } else { ed.x_of(Pos::new(l, usize::MAX)) + 1 };
            let (x0, x1) = (x0.max(ed.left) - ed.left, x1.saturating_sub(ed.left).min(g.cols));
            if x1 > x0 {
                p.rect(R { x: g.text.x + x0 as f32 * cw, y, w: (x1 - x0) as f32 * cw, h: ch }, SELECT);
            }
        }
        // Line number, right-aligned with two cells before the text.
        let num = (l + 1).to_string();
        let nx = g.gutter.x + g.gutter.w - (num.len() as f32 + 2.0) * cw;
        for (i, c) in num.chars().enumerate() {
            glyphs.push((c, 0, nx + i as f32 * cw, y + base, if here { MUTED } else { FAINT }));
        }
        let spans = ed.hl.get(l).map(Vec::as_slice).unwrap_or(&[]);
        let mut si = 0;
        let mut x = 0usize;
        for (col, c) in ed.lines[l].chars().enumerate() {
            while si < spans.len() && spans[si].1 <= col {
                si += 1;
            }
            let (fg, style) = spans.get(si).filter(|s| s.0 <= col).map_or((TEXT, 0), |s| syntax_style(s.2));
            let w = if c == '\t' { crate::editor::TAB - x % crate::editor::TAB } else { 1 };
            if x >= ed.left + g.cols {
                break;
            }
            if x >= ed.left && c != ' ' && c != '\t' {
                glyphs.push((c, style, g.text.x + (x - ed.left) as f32 * cw, y + base, fg));
            }
            x += w;
        }
    }
    for &(c, style, x, y, fg) in &glyphs {
        if let Some((gl, gx, gy)) = p.fonts.cell(c, style) {
            p.glyph(gl, x + gx as f32, y + gy as f32, fg);
        }
    }
    *p.cells = glyphs;
    let finding = ed.search.as_ref().is_some_and(|s| s.focused);
    if let (Some(bar), Some(s)) = (g.bar, &ed.search) {
        let count = match (s.query.is_empty(), s.matches.len()) {
            (true, _) => String::new(),
            (false, 0) => "No results".into(),
            (false, n) => format!("{}/{n}", ed.match_index().map_or("?".into(), |i| i.to_string())),
        };
        let none = !s.query.is_empty() && s.matches.is_empty();
        search_bar(app, p, &s.query, s.case, focus && s.focused, none, &count, bar);
    }
    if let (Some(bar), Some(lang)) = (g.offer, app.shown_offer(ed)) {
        offer_bar(app, p, lang, bar);
    }
    // Bar cursor; hidden when the pane or the find bar has the keyboard (as in Zed).
    let cx = ed.x_of(ed.cur);
    if focus && !finding && ed.cur.line >= ed.top && cx >= ed.left && cx <= ed.left + g.cols {
        let y = g.text.y + (ed.cur.line - ed.top) as f32 * ch;
        if y < body.y + body.h {
            p.rect(R { x: g.text.x + (cx - ed.left) as f32 * cw, y, w: app.px(2.0), h: ch }, ACCENT);
        }
    }
}

/// The offer to install a file's language: "Highlight Rust files?  [Install] [Not now]".
fn offer_bar(app: &App, p: &mut Painter, lang: &crate::languages::Entry, bar: R) {
    let line = app.hairline();
    p.rect(bar, SIDEBAR);
    p.rect(R { y: bar.y + bar.h - line, h: line, ..bar }, BORDER);
    let (install, later) = app.offer_buttons(bar);
    let busy = app.lang_installing.contains(lang.name.as_str());
    let msg = if busy {
        format!("Installing {} highlighting…", lang.title)
    } else {
        format!("Highlight {} files? pmux can install its grammar.", lang.title)
    };
    let pad = app.px(12.0);
    p.text(&msg, R { x: bar.x + pad, w: (install.x - bar.x - 2.0 * pad).max(0.0), ..bar }, 13.0, MUTED, false);
    if !busy {
        p.rect(install, ACCENT);
        p.text_centered("Install", install, 12.0, BG);
        p.outline(later, line, BORDER);
        p.text_centered("Not now", later, 12.0, MUTED);
    }
}

/// A find bar (over an editor or a terminal): query field, match-case toggle, match count.
#[allow(clippy::too_many_arguments)]
fn search_bar(app: &App, p: &mut Painter, query: &str, case: bool, active: bool, none: bool, count: &str, bar: R) {
    let line = app.hairline();
    p.rect(bar, SIDEBAR);
    p.rect(R { y: bar.y + bar.h - line, h: line, ..bar }, BORDER);
    let pad = app.px(8.0);
    let field =
        R { x: bar.x + pad, y: bar.y + app.px(6.0), w: app.px(320.0).min(bar.w * 0.6), h: bar.h - app.px(12.0) };
    p.rect(field, BG);
    p.outline(
        field,
        line,
        if none {
            DANGER
        } else if active {
            ACCENT
        } else {
            BORDER
        },
    );
    let tx = field.x + app.px(8.0);
    let tr = R { x: tx, w: field.w - app.px(16.0), ..field };
    let w = if query.is_empty() {
        p.text("Search…", tr, 13.0, FAINT, false).min(0.0)
    } else {
        p.text(query, tr, 13.0, TEXT, false)
    };
    if active {
        p.rect(
            R {
                x: (tx + w).min(field.x + field.w - app.px(6.0)),
                y: field.y + app.px(5.0),
                w: app.px(1.5),
                h: field.h - app.px(10.0),
            },
            TEXT,
        );
    }
    // Match case: highlighted when on (⌥⌘C).
    let aa = R { x: field.x + field.w + app.px(6.0), w: app.px(26.0), ..field };
    if case {
        p.rect(aa, SELECT);
    }
    p.text_centered("Aa", aa, 12.0, if case { TEXT } else { MUTED });
    p.text(
        count,
        R { x: aa.x + aa.w + app.px(10.0), w: (bar.x + bar.w - aa.x - aa.w - app.px(18.0)).max(0.0), ..field },
        12.0,
        MUTED,
        false,
    );
}

/// A project search tab (⌘⇧F): query bar with Zed's toggles, then each file's matching lines.
fn project_search(app: &App, p: &mut Painter, s: &crate::search::ProjectSearch, body: R, focus: bool) {
    use crate::search::Row;
    let g = app.search_geom(body);
    let line = app.hairline();
    let bar = g.bar;
    p.rect(bar, SIDEBAR);
    p.rect(R { y: bar.y + bar.h - line, h: line, ..bar }, BORDER);
    let field = g.field;
    p.rect(field, BG);
    p.outline(
        field,
        line,
        if s.error.is_some() {
            DANGER
        } else if focus {
            ACCENT
        } else {
            BORDER
        },
    );
    let tx = field.x + app.px(8.0);
    let tr = R { x: tx, w: field.w - app.px(16.0), ..field };
    let w = if s.query.text.is_empty() {
        p.text("Search all files…", tr, 13.0, FAINT, false).min(0.0)
    } else {
        p.text(&s.query.text, tr, 13.0, TEXT, false)
    };
    if focus {
        p.rect(
            R {
                x: (tx + w).min(field.x + field.w - app.px(6.0)),
                y: field.y + app.px(5.0),
                w: app.px(1.5),
                h: field.h - app.px(10.0),
            },
            TEXT,
        );
    }
    for (t, (label, on)) in g.toggles.iter().zip([("Aa", s.query.case), ("ab", s.query.word), (".*", s.query.regex)]) {
        if on {
            p.rect(*t, SELECT);
        }
        p.text_centered(label, *t, 12.0, if on { TEXT } else { MUTED });
        if label == "ab" {
            // Whole word: a bar under the letters.
            p.rect(
                R { x: t.x + app.px(8.0), y: t.y + t.h - app.px(6.0), w: t.w - app.px(16.0), h: line.max(1.0) },
                if on { TEXT } else { MUTED },
            );
        }
    }
    let last = g.toggles[2];
    let info = if let Some(e) = &s.error {
        e.clone()
    } else if s.running.is_some() {
        "Searching…".into()
    } else if let (Some(f), Some(_)) = (&s.found, &s.searched) {
        let (n, files) = (s.hits, f.files.len());
        if n == 0 {
            "No results".into()
        } else {
            format!(
                "{n}{} result{} in {files} file{}",
                if f.truncated { "+" } else { "" },
                if n == 1 { "" } else { "s" },
                if files == 1 { "" } else { "s" }
            )
        }
    } else if s.searched.as_ref() != Some(&s.query) && !s.query.text.is_empty() {
        "Enter to search".into()
    } else {
        String::new()
    };
    let ix = last.x + last.w + app.px(10.0);
    p.text(
        &info,
        R { x: ix, w: (bar.x + bar.w - ix - app.px(8.0)).max(0.0), ..field },
        12.0,
        if s.error.is_some() { DANGER } else { MUTED },
        false,
    );

    let Some(found) = &s.found else { return };
    let (cw, ch) = (app.cell_w, app.cell_h);
    let base = p.fonts.baseline;
    let mut glyphs = std::mem::take(p.cells);
    glyphs.clear();
    let pad = app.px(10.0);
    let gutter = 6.0 * cw;
    for (k, row) in s.rows.iter().enumerate().skip(s.top).take(g.rows() + 1) {
        let y = g.list.y + (k - s.top) as f32 * g.row_h;
        if y >= g.list.y + g.list.h {
            break;
        }
        let r = R { x: g.list.x, y, w: g.list.w, h: g.row_h };
        match *row {
            Row::File(i) => {
                let fh = &found.files[i];
                let (dir, name) = fh.path.rsplit_once('/').unwrap_or(("", &fh.path));
                let ic = app.px(16.0);
                if k > 0 {
                    p.rect(R { y: r.y, h: line, ..r }, BORDER);
                }
                p.icon(icons::files::for_name(name), R { x: r.x + pad, w: ic, ..r }, MUTED);
                let x = r.x + pad + ic + app.px(8.0);
                let cnt = fh.hits.len().to_string();
                let right = r.x + r.w - pad;
                let cl = p.text_right(&cnt, right, r, 11.0, FAINT, false);
                let nw = p.text(name, R { x, w: (cl - x - app.px(8.0)).max(0.0), ..r }, 13.0, TEXT, true);
                let dx = x + nw + app.px(8.0);
                if !dir.is_empty() && dx < cl - app.px(8.0) {
                    p.text(dir, R { x: dx, w: cl - app.px(8.0) - dx, ..r }, 12.0, MUTED, false);
                }
            }
            Row::Hit(i, j) => {
                let h = &found.files[i].hits[j];
                let sel = k == s.sel;
                if sel {
                    p.rect(r, if focus { SELECT } else { HOVER });
                }
                let ty = y + ((g.row_h - ch) / 2.0).round();
                let num = (h.line + 1).to_string();
                let nx = r.x + pad + gutter - (num.len() as f32 + 1.0) * cw;
                for (n, c) in num.chars().enumerate() {
                    glyphs.push((c, 0, nx + n as f32 * cw, ty + base, if sel { MUTED } else { FAINT }));
                }
                let tx0 = r.x + pad + gutter + cw;
                let cols = ((r.x + r.w - pad - tx0) / cw).floor().max(0.0) as usize;
                // Leading indentation dropped, so lines from deep inside blocks still read.
                let skip = h.text.chars().take_while(|c| c.is_whitespace()).count();
                let mut x = 0usize;
                let mut xs = Vec::with_capacity(h.text.len());
                for (n, c) in h.text.chars().enumerate() {
                    xs.push(x);
                    if n < skip {
                        continue;
                    }
                    let w = if c == '\t' { crate::editor::TAB - x % crate::editor::TAB } else { 1 };
                    if x + w > cols {
                        break;
                    }
                    if c != ' ' && c != '\t' {
                        let hit = h.ranges.iter().any(|&(a, b)| n >= a && n < b);
                        glyphs.push((c, 0, tx0 + x as f32 * cw, ty + base, if hit { TEXT } else { MUTED }));
                    }
                    x += w;
                }
                xs.push(x);
                for &(a, b) in &h.ranges {
                    let (x0, x1) =
                        (xs.get(a.max(skip)).copied().unwrap_or(x), xs.get(b).copied().unwrap_or(x).min(cols));
                    if x1 > x0 {
                        p.rect(R { x: tx0 + x0 as f32 * cw, y: ty, w: (x1 - x0) as f32 * cw, h: ch }, MATCH);
                    }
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
    if s.rows.is_empty() && s.searched.is_some() && s.running.is_none() {
        let r = R { y: g.list.y + app.px(20.0), h: app.px(20.0), ..g.list };
        p.text_centered("No results", r, 13.0, MUTED);
    }
}
