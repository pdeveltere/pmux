//! Things drawn over the panes: go-to-file finder, context menu, link tooltip, status bar.
use super::*;

/// "Go to file" popup (⌘P), like Zed's file finder: query on top, matches below.
pub(super) fn finder(app: &App, p: &mut Painter) {
    let Some(f) = &app.finder else { return };
    let r = app.finder_rect();
    let b = app.hairline();
    p.rect(
        R { x: r.x - app.px(2.0), y: r.y + app.px(4.0), w: r.w + app.px(4.0), h: r.h + app.px(4.0) },
        [0.0, 0.0, 0.0, 0.35],
    );
    p.rect(r, th().border);
    p.rect(r.inset(b), th().menu_bg);

    let input = app.finder_input();
    p.rect(R { y: input.y + input.h, h: b, ..input }, th().border);
    let pad = app.px(12.0);
    let ir = R { x: input.x + pad, w: input.w - 2.0 * pad, ..input };
    let placeholder = match f.pick {
        Some("theme") => "Select a theme…",
        Some("font_family" | "ui_font_family") => "Select a font…",
        Some(_) => "Select…",
        None => "Search project files...",
    };
    let tw = if f.query.is_empty() {
        p.text(placeholder, ir, 14.0, th().faint, false);
        0.0
    } else {
        p.text(&f.query, ir, 14.0, th().text, false)
    };
    let ch = app.px(18.0);
    p.rect(
        R { x: ir.x + tw + app.px(1.0), y: input.y + ((input.h - ch) / 2.0).round(), w: app.px(1.5), h: ch },
        th().accent,
    );

    if f.matches.is_empty() {
        let msg = if f.loading {
            "Indexing files…"
        } else if f.files.is_empty() {
            "No files"
        } else {
            "No matches"
        };
        let row = app.finder_row(0);
        p.text(msg, R { x: row.x + app.px(8.0), w: row.w - app.px(16.0), ..row }, 13.0, th().muted, false);
        return;
    }
    for (k, i) in (f.nav.top..f.matches.len()).take(app.finder_rows()).enumerate() {
        let row = app.finder_row(k);
        if i == f.nav.sel {
            p.rect(row, th().select);
        } else if f.hover == Some(i) {
            p.rect(row, th().hover);
        }
        let m = &f.matches[i];
        let path = &f.files[m.file];
        if f.pick.is_some() {
            let tx = row.x + app.px(10.0);
            highlighted(p, path, 0, &m.pos, R { x: tx, w: row.x + row.w - app.px(10.0) - tx, ..row }, 13.0, th().text);
            continue;
        }
        let (dir, name) = path.rsplit_once('/').map_or(("", path.as_str()), |(d, n)| (d, n));
        let name_at = path.chars().count() - name.chars().count();
        let ic = app.px(16.0);
        p.icon(icons::files::for_name(name), R { x: row.x + app.px(8.0), w: ic, ..row }, th().muted);
        let tx = row.x + app.px(8.0) + ic + app.px(8.0);
        let end = row.x + row.w - app.px(8.0);
        let nw = highlighted(p, name, name_at, &m.pos, R { x: tx, w: end - tx, ..row }, 13.0, th().text);
        let dx = tx + nw + app.px(8.0);
        if !dir.is_empty() && dx < end {
            highlighted(p, dir, 0, &m.pos, R { x: dx, w: end - dx, ..row }, 12.0, th().muted);
        }
    }
}

/// Right-click context menu, drawn on top of everything.
pub(super) fn menu(app: &App, p: &mut Painter) {
    let Some(m) = &app.menu else { return };
    let (w, h) = app.menu_size(&m.items);
    let r = R { x: m.x, y: m.y, w, h };
    // Soft shadow, border, body.
    p.rect(
        R { x: r.x - app.px(1.0), y: r.y + app.px(2.0), w: r.w + app.px(2.0), h: r.h + app.px(2.0) },
        [0.0, 0.0, 0.0, 0.35],
    );
    p.rect(r, th().border);
    let b = app.hairline();
    p.rect(r.inset(b), th().menu_bg);
    for (i, (ir, (label, a))) in app.menu_rects().into_iter().zip(&m.items).enumerate() {
        if matches!(a, Action::Sep) {
            p.rect(
                R { x: ir.x + app.px(4.0), y: ir.y + (ir.h / 2.0).floor(), w: ir.w - app.px(8.0), h: b },
                th().border,
            );
            continue;
        }
        if m.hover == Some(i) {
            p.rect(ir, th().select);
        }
        let danger = matches!(a, Action::Delete(_));
        // A label's shortcut follows a double space ("Rename  F2"): drawn muted, flush right.
        let (label, key) = label.split_once("  ").map_or((label.as_str(), ""), |(l, k)| (l, k.trim()));
        let (pad, mut text_w) = (app.px(10.0), ir.w - app.px(20.0));
        if !key.is_empty() {
            let kw = p.measure(key, 12.0, false);
            let kx = ir.x + ir.w - pad - kw;
            p.text(key, R { x: kx, w: kw + 1.0, ..ir }, 12.0, th().muted, false);
            text_w = kx - app.px(8.0) - (ir.x + pad);
        }
        p.text(label, R { x: ir.x + pad, w: text_w, ..ir }, 13.0, if danger { th().danger } else { th().text }, false);
    }
}

/// Zed's symlink tooltip: the link's target, then "Symbolic Link" muted, below the mouse.
pub(super) fn link_tooltip(app: &App, p: &mut Painter) {
    let Some(target) = app.link_tooltip().and_then(|i| app.explorer()?.entries.get(i)?.link.as_ref()) else { return };
    let title = target.display().to_string();
    let (pad, line_h) = (app.px(8.0), app.px(18.0));
    let w = p.measure(&title, 13.0, false).max(p.measure("Symbolic Link", 12.0, false)) + 2.0 * pad;
    let h = 2.0 * line_h + 2.0 * app.px(5.0);
    let (mx, my) = app.mouse;
    let x = mx.min(app.w - w - app.px(4.0)).max(0.0);
    let y = if my + app.px(18.0) + h <= app.h { my + app.px(18.0) } else { (my - app.px(6.0) - h).max(0.0) };
    let r = R { x, y, w, h };
    p.rect(
        R { x: r.x - app.px(1.0), y: r.y + app.px(2.0), w: r.w + app.px(2.0), h: r.h + app.px(2.0) },
        [0.0, 0.0, 0.0, 0.35],
    );
    p.rect(r, th().border);
    p.rect(r.inset(app.hairline()), th().menu_bg);
    let row = |k: f32| R { x: r.x + pad, y: r.y + app.px(5.0) + k * line_h, w: r.w - 2.0 * pad + 1.0, h: line_h };
    p.text(&title, row(0.0), 13.0, th().text, false);
    p.text("Symbolic Link", row(1.0), 12.0, th().muted, false);
}

pub(super) fn status(app: &App, p: &mut Painter) {
    let r = app.status_rect();
    p.rect(r, th().sidebar);
    p.rect(R { h: app.hairline(), ..r }, th().border);
    let x = app.px(14.0);
    if let Some(pr) = app.prompt.as_ref().filter(|p| !p.inline) {
        let lw = p.text(&format!("{}:", pr.label), R { x, ..r }, 12.0, th().accent, true);
        let ix = x + lw + app.px(8.0);
        prompt_caret(app, p, pr, ix, R { y: r.y + app.px(2.0), h: r.h - app.px(4.0), ..r }, 12.0, r.w);
        p.text(&pr.input, R { x: ix, ..r }, 12.0, th().text, false);
        p.text_right("Enter confirm · Esc cancel · Tab complete", r.w - x, r, 12.0, th().faint, false);
        return;
    }
    // Shortcut hints only when asked for (settings.toml); the prefix mode always says it's on.
    let inline = app.prompt.as_ref().filter(|p| p.inline);
    let right = if let Some(pr) = inline {
        if matches!(pr.kind, PromptKind::AddProject(_)) {
            "Enter create · Esc cancel · Tab complete"
        } else if matches!(pr.kind, PromptKind::Rename(_)) {
            "Enter rename · Esc cancel"
        } else {
            "Enter create · Esc cancel"
        }
    } else if !app.settings.shortcut_hints {
        if app.prefix {
            "C-a"
        } else {
            ""
        }
    } else if app.finder.is_some() {
        "↑↓ select · Enter open · Esc close"
    } else if app.prefix {
        "| split · t tab · 1-9 tab · h/l focus · x close · c clear · j/k worktree · n attention · Tab sidebar · b/a/f hide panels · q quit"
    } else {
        let fed =
            app.focused().filter(|_| app.focus == Focus::Panes).and_then(|id| app.panes.get(&id)?.editor.as_ref());
        let editing = fed.is_some();
        let finding = fed.and_then(|e| e.search.as_ref()).is_some_and(|s| s.focused);
        match app.focus {
            Focus::Panes if finding => "Enter next · ⇧Enter previous · ⌘G/⌘⇧G next/previous · ⌥⌘C match case · Esc close",
            Focus::Panes if app.focused().and_then(|id| app.panes.get(&id)).is_some_and(|p| p.search.is_some()) => {
                "Enter search / open · ↑↓ select · ⌥⌘C case · ⌥⌘W word · ⌥⌘X regex · ⌘W close"
            }
            Focus::Panes if app.focused_settings().is_some() => {
                "type to search · ↑↓ select · Enter switch · Tab next section · ⌘W close"
            }
            Focus::Panes if editing => "⌘F find · ⌘S save · ⌘Z undo · ⌘⇧Z redo · ⌘X/C line or selection · ⌘[ ] indent · ⌘W close · ⌘T terminal tab",
            Focus::Files => "Enter open · ←→ fold · F2/r rename · right-click for actions · Esc back · ⌘⇧E hide",
            Focus::Sidebar => "Enter open · right-click for actions · a add project · w worktree · W workspace · x delete",
            Focus::Panes => "⌘P go to file · ⌘⇧F find in project · ⌘T tab · ⌘⇧[ ] tabs · ⌘D split · ⌘[ ] focus · ⌘K clear · ⌘E sidebar · ⌘B ⌘⇧A ⌘⇧E panels · ⌘↑↓ worktree · C-a prefix",
        }
    };
    let (mut fx, mut rx) = (x, r.w - x);
    for (panel, b) in app.panel_buttons() {
        if app.status_hover == Some(panel) {
            p.rect(b, th().hover);
        }
        let icon = match panel {
            Panel::Sidebar => &icons::PANEL_LEFT,
            Panel::Agents => &icons::BOT,
            Panel::Files => &icons::PANEL_RIGHT,
        };
        p.icon(icon, b, if app.panel_shown(panel) { th().text } else { th().faint });
        if b.x > r.w / 2.0 {
            rx = rx.min(b.x - app.px(10.0));
        } else {
            fx = b.x + b.w + app.px(10.0);
        }
    }
    let rw = p.measure(right, 12.0, app.prefix);
    let lw =
        p.text(app.flash_text().unwrap_or_default(), R { x: fx, w: rx - rw - x - fx, ..r }, 12.0, th().muted, false);
    if rx > rw + lw + x + fx {
        p.text_right(right, rx, r, 12.0, if app.prefix { th().accent } else { th().faint }, app.prefix);
    }
}
