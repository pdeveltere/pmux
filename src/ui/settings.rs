//! The settings tab (⌘,), laid out like Zed's settings editor: search and sections on the left,
//! the settings with their switches on the right.
use super::*;
use crate::app::{SettingsItem as Item, SettingsTab};
use crate::settings::FIELDS;

/// Switch track when off.
const SWITCH_OFF: C = rgb(0x3a, 0x3a, 0x42);

pub(super) fn settings(app: &App, p: &mut Painter, t: &SettingsTab, body: R, focus: bool) {
    let g = app.settings_geom(body, t);
    let line = app.hairline();
    let shown = t.shown();
    let sel = shown.get(t.sel).copied();

    // Left column: search field, sections, the file.
    p.rect(g.nav, SIDEBAR);
    p.rect(R { x: g.nav.x + g.nav.w - line, w: line, ..g.nav }, BORDER);
    let f = g.search;
    p.round_rect(f, app.px(4.0), if focus { ACCENT } else { BORDER });
    p.round_rect(f.inset(line), app.px(4.0) - line, BG);
    let tx = f.x + app.px(8.0);
    let tr = R { x: tx, w: f.w - app.px(16.0), ..f };
    let w = if t.query.is_empty() {
        p.text("Search settings…", tr, 13.0, FAINT, false).min(0.0)
    } else {
        p.text(&t.query, tr, 13.0, TEXT, false)
    };
    if focus {
        let x = (tx + w).min(f.x + f.w - app.px(6.0));
        p.rect(R { x, y: f.y + app.px(7.0), w: app.px(1.5), h: f.h - app.px(14.0) }, TEXT);
    }
    let cur = sel.map(|i| FIELDS[i].section);
    for &(s, r) in &g.sections {
        let has = shown.iter().any(|&i| FIELDS[i].section == s);
        if cur == Some(s) {
            p.round_rect(r, app.px(4.0), if focus { SELECT } else { HOVER });
        }
        let color = if !has {
            FAINT
        } else if cur == Some(s) {
            TEXT
        } else {
            MUTED
        };
        p.text(s, R { x: r.x + app.px(10.0), w: r.w - app.px(20.0), ..r }, 13.0, color, false);
    }
    p.round_rect(g.edit, app.px(4.0), BORDER);
    p.round_rect(g.edit.inset(line), app.px(4.0) - line, MENU_BG);
    p.text_centered("Edit in settings.toml", g.edit, 12.0, MUTED);

    // Right: the list, scrolled. Lines partly scrolled out are left out (nothing clips).
    let c = g.content;
    let visible = |r: R| r.y >= c.y && r.y + r.h <= c.y + c.h;
    if visible(g.title) {
        let tw = p.text("Settings", g.title, 20.0, TEXT, true);
        if let Some(e) = &app.settings_error {
            let x = g.title.x + tw + app.px(16.0);
            p.text(e, R { x, w: (g.title.x + g.title.w - x).max(0.0), ..g.title }, 12.0, DANGER, false);
        }
    }
    for (k, &(it, r)) in g.items.iter().enumerate() {
        if !visible(r) {
            continue;
        }
        match it {
            Item::Section(s) => {
                let tr = R { y: r.y + app.px(14.0), h: r.h - app.px(20.0), ..r };
                p.text(s, tr, 15.0, TEXT, true);
                p.rect(R { y: r.y + r.h - line, h: line, ..r }, BORDER);
            }
            Item::Field(i) => {
                let fd = &FIELDS[i];
                if sel == Some(i) {
                    let hr = R { x: r.x - app.px(10.0), w: r.w + app.px(20.0), ..r }.inset(app.px(3.0));
                    p.round_rect(hr, app.px(6.0), if focus { SELECT } else { HOVER });
                }
                let sw = g.switch(app, r);
                let tw = (sw.x - r.x - app.px(16.0)).max(0.0);
                p.text(fd.title, R { y: r.y + app.px(12.0), h: app.px(20.0), w: tw, ..r }, 13.0, TEXT, false);
                p.text(fd.desc, R { y: r.y + app.px(32.0), h: app.px(18.0), w: tw, ..r }, 12.0, MUTED, false);
                switch(app, p, sw, (fd.get)(&app.settings));
                let next_is_field = matches!(g.items.get(k + 1), Some((Item::Field(_), _)));
                if next_is_field {
                    p.rect(R { y: r.y + r.h - line, h: line, ..r }, BORDER);
                }
            }
        }
    }
    if shown.is_empty() {
        let r = R { y: g.title.y + g.title.h + app.px(24.0), h: app.px(20.0), ..g.title };
        p.text("No matching settings", r, 13.0, MUTED, false);
    }
}

/// An on/off switch: rounded track, round knob on the side it's set to.
fn switch(app: &App, p: &mut Painter, r: R, on: bool) {
    p.round_rect(r, r.h / 2.0, if on { ACCENT } else { SWITCH_OFF });
    let d = r.h - app.px(4.0);
    let cx = if on { r.x + r.w - r.h / 2.0 } else { r.x + r.h / 2.0 };
    p.dot(cx, r.y + r.h / 2.0, d, if on { TEXT } else { MUTED });
}
