//! The settings tab (⌘,), laid out like Zed's settings editor: search and sections on the left,
//! the settings with their switches on the right.
use super::*;
use crate::app::{default_font, stepper_buttons};
use crate::app::{SettingsItem as Item, SettingsTab};
use crate::settings::{Kind, FIELDS};

pub(super) fn settings(app: &App, p: &mut Painter, t: &SettingsTab, body: R, focus: bool) {
    let g = app.settings_geom(body, t);
    let line = app.hairline();
    let shown = t.shown();
    let sel = shown.get(t.sel).copied();

    // Left column: search field, sections, the file.
    p.rect(g.nav, th().sidebar);
    p.rect(R { x: g.nav.x + g.nav.w - line, w: line, ..g.nav }, th().border);
    let f = g.search;
    p.round_rect(f, app.px(4.0), if focus { th().accent } else { th().border });
    p.round_rect(f.inset(line), app.px(4.0) - line, th().bg);
    field_text(app, p, f, &t.query, "Search settings…", focus.then(|| app.px(7.0)));
    let cur = sel.map(|i| FIELDS[i].section);
    for &(s, r) in &g.sections {
        let has = shown.iter().any(|&i| FIELDS[i].section == s);
        if cur == Some(s) {
            p.round_rect(r, app.px(4.0), if focus { th().select } else { th().hover });
        }
        let color = if !has {
            th().faint
        } else if cur == Some(s) {
            th().text
        } else {
            th().muted
        };
        p.text(s, R { x: r.x + app.px(10.0), w: r.w - app.px(20.0), ..r }, 13.0, color, false);
    }
    p.round_rect(g.edit, app.px(4.0), th().border);
    p.round_rect(g.edit.inset(line), app.px(4.0) - line, th().menu_bg);
    p.text_centered("Edit in settings.toml", g.edit, 12.0, th().muted);

    // Right: the list, scrolled. Lines partly scrolled out are left out (nothing clips).
    let c = g.content;
    let visible = |r: R| r.y >= c.y && r.y + r.h <= c.y + c.h;
    if visible(g.title) {
        let tw = p.text("Settings", g.title, 20.0, th().text, true);
        if let Some(e) = &app.settings_error {
            let x = g.title.x + tw + app.px(16.0);
            p.text(e, R { x, w: (g.title.x + g.title.w - x).max(0.0), ..g.title }, 12.0, th().danger, false);
        }
    }
    for (k, &(it, r)) in g.items.iter().enumerate() {
        if !visible(r) {
            continue;
        }
        match it {
            Item::Section(s) => {
                let tr = R { y: r.y + app.px(14.0), h: r.h - app.px(20.0), ..r };
                p.text(s, tr, 15.0, th().text, true);
                p.rect(R { y: r.y + r.h - line, h: line, ..r }, th().border);
            }
            Item::Field(i) => {
                let fd = &FIELDS[i];
                if sel == Some(i) {
                    let hr = R { x: r.x - app.px(10.0), w: r.w + app.px(20.0), ..r }.inset(app.px(3.0));
                    p.round_rect(hr, app.px(6.0), if focus { th().select } else { th().hover });
                }
                let sw = g.control(app, r, &fd.kind);
                let tw = (sw.x - r.x - app.px(16.0)).max(0.0);
                p.text(fd.title, R { y: r.y + app.px(12.0), h: app.px(20.0), w: tw, ..r }, 13.0, th().text, false);
                // The terminal font's row is written in that font, so trying one out shows here too.
                let mono = fd.key == "font_family";
                let dr = R { y: r.y + app.px(32.0), h: app.px(18.0), w: tw, ..r };
                p.text_in(fd.desc, dr, 12.0, th().muted, false, mono);
                match fd.kind {
                    Kind::Bool(get) => switch(app, p, sw, get(&app.settings)),
                    Kind::Number { get, min, max, .. } => {
                        let v = get(&app.settings);
                        stepper(app, p, sw, &format!("{v}"), v > min, v < max);
                    }
                    Kind::Pick(get) => {
                        let v = get(&app.settings);
                        dropdown(app, p, sw, if v.is_empty() { default_font(fd.key) } else { v }, mono);
                    }
                }
                let next_is_field = matches!(g.items.get(k + 1), Some((Item::Field(_), _)));
                if next_is_field {
                    p.rect(R { y: r.y + r.h - line, h: line, ..r }, th().border);
                }
            }
        }
    }
    if shown.is_empty() {
        let r = R { y: g.title.y + g.title.h + app.px(24.0), h: app.px(20.0), ..g.title };
        p.text("No matching settings", r, 13.0, th().muted, false);
    }
}

/// An on/off switch: rounded track, round knob on the side it's set to.
fn switch(app: &App, p: &mut Painter, r: R, on: bool) {
    p.round_rect(r, r.h / 2.0, if on { th().accent } else { th().switch_off });
    let d = r.h - app.px(4.0);
    let cx = if on { r.x + r.w - r.h / 2.0 } else { r.x + r.h / 2.0 };
    p.dot(cx, r.y + r.h / 2.0, d, if on { th().on_accent } else { th().muted });
}

/// A bordered box for a control.
fn control_box(app: &App, p: &mut Painter, r: R) {
    let line = app.hairline();
    p.round_rect(r, app.px(4.0), th().border);
    p.round_rect(r.inset(line), app.px(4.0) - line, th().menu_bg);
}

/// A number between − and + buttons (dimmed at their limits).
fn stepper(app: &App, p: &mut Painter, r: R, value: &str, down: bool, up: bool) {
    control_box(app, p, r);
    let (minus, plus) = stepper_buttons(app, r);
    let line = app.hairline();
    p.rect(R { x: minus.x + minus.w, w: line, ..minus.inset(app.px(4.0)) }, th().border);
    p.rect(R { x: plus.x - line, w: line, ..plus.inset(app.px(4.0)) }, th().border);
    let ic = app.px(14.0);
    let centred = |b: R| R { x: b.x + ((b.w - ic) / 2.0).round(), w: ic, ..b };
    p.icon(&icons::MINUS, centred(minus), if down { th().text } else { th().faint });
    p.icon(&icons::PLUS, centred(plus), if up { th().text } else { th().faint });
    let mid = R { x: minus.x + minus.w, w: plus.x - minus.x - minus.w, ..r };
    p.text_centered(value, mid, 13.0, th().text);
}

/// The current choice and a chevron: opens the picker.
fn dropdown(app: &App, p: &mut Painter, r: R, value: &str, mono: bool) {
    control_box(app, p, r);
    let ic = app.px(14.0);
    let pad = app.px(10.0);
    let chev = R { x: r.x + r.w - pad - ic, w: ic, ..r };
    p.icon(&icons::CHEVRON_DOWN, chev, th().muted);
    let tr = R { x: r.x + pad, w: (chev.x - r.x - 2.0 * pad).max(0.0), ..r };
    p.text_in(value, tr, 13.0, th().text, false, mono);
}
