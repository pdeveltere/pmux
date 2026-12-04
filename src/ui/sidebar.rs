//! Sidebar panels: the folder tree with its worktrees, agents, and the file explorer.
use super::*;

/// Sidebar: the folder tree and git folders' worktrees, drawn like the explorer (Zed's project panel).
pub(super) fn sidebar(app: &App, p: &mut Painter) {
    if !dock_panel(app, p, Panel::Sidebar) {
        return;
    }
    panel_header(app, p, app.sidebar_header(), "Workspaces", app.focus == Focus::Sidebar);
    // + opens a new workspace at ~.
    header_plus(app, p, app.sidebar_plus(), Panel::Sidebar);
    let rows = app.rows();
    let flat = app.flat();
    let tree = app.sidebar_tree(rows.len());
    let levels: Vec<usize> = rows.iter().map(|r| r.level()).collect();
    let sel = app.sel.min(rows.len().saturating_sub(1));
    let current_row = rows.iter().position(|r| app.row_view(*r).is_some() && app.row_view(*r) == app.current);
    let selected = |i: usize| app.focus == Focus::Sidebar && i == sel;
    let bg = |i: usize| row_bg(selected(i), Some(i) == current_row, app.hover == Some(i));
    let active = |start: usize| current_row.is_some_and(|c| c > start && c < subtree_end(&rows, start));

    draw_tree(app, p, tree, &levels, bg, active, |p, i, t| {
        let current = Some(i) == current_row;
        let mut behind_of: Option<&std::path::Path> = None;
        let mut branch: Option<&str> = None;
        let (label, icon, fg, bold, panes): (String, &'static Icon, C, bool, Vec<u32>) = match rows[i] {
            Row::Folder(fi, depth) => {
                let f = flat[fi].1;
                let folded = app.folded.contains(&folder_key(&f.path));
                // Its own folder's panes; folded, everything under it rolls up into it too.
                let panes: Vec<u32> = if folded {
                    f.view_paths().iter().flat_map(|v| app.panes_in(v)).collect()
                } else {
                    app.panes_in(&f.path)
                };
                if f.worktrees.is_some() {
                    behind_of = Some(&f.path);
                    branch = f.off_branch();
                }
                (f.name.clone(), folder(f.can_fold() && !folded), th().text, depth == 0, panes)
            }
            Row::Wt(fi, ti, _) => {
                let w = &flat[fi].1.worktrees.as_ref().expect("row has worktrees")[ti];
                let panes = app.panes_in(&w.path);
                behind_of = Some(&w.path);
                let dim = panes.is_empty() || app.removing.contains(&w.path);
                (w.branch.clone(), &icons::BRANCH, if dim { th().muted } else { th().text }, false, panes)
            }
            // The name of a new project / worktree being typed: an edit field over the row, like a
            // new folder in Zed's project panel.
            Row::New(..) => {
                let pr = app.prompt.as_ref().expect("a new row has its prompt");
                let icon = if matches!(pr.kind, PromptKind::NewWorktree(_)) { &icons::BRANCH } else { &icons::FOLDER };
                p.rect(t.bg, th().accent);
                p.rect(t.bg.inset(app.hairline()), th().sidebar);
                prompt_caret(app, p, pr, t.text_x, t.bg, 13.0, t.right);
                return RowLook {
                    icon,
                    icon_color: th().muted,
                    label: pr.input.clone(),
                    label_color: th().text,
                    bold: false,
                    label_end: t.right - app.px(4.0),
                };
            }
        };
        let r = t.bg;
        // One state dot on the right: the most urgent of the row's panes.
        let (dd, gap) = (app.px(7.0), app.px(5.0));
        // Stateless panes (plain shells) and idle agents get no dot: a done agent's dot goes once
        // it's been looked at.
        let st = panes.iter().filter_map(|id| app.panes[id].state()).filter(|s| *s != State::Idle).max();
        let dots_w = if st.is_some() { dd + gap } else { 0.0 };
        if let Some(st) = st {
            p.state_mark(t.right - dd / 2.0, r.y + r.h / 2.0, dd, st, th().sidebar);
        }
        let mut label_end = t.right - dots_w - app.px(4.0);
        // Behind upstream: red ↓N, left of the dots.
        if let Some(n) = behind_of.and_then(|v| app.behind.get(v)) {
            label_end = p.text_right(&format!("\u{2193}{n}"), label_end, r, 11.5, th().behind, false) - app.px(6.0);
        }
        // Being deleted in the background; it leaves the tree once git is done.
        if behind_of.is_some_and(|v| app.removing.contains(v)) {
            label_end = p.text_right("deleting\u{2026}", label_end, r, 11.5, th().muted, false) - app.px(6.0);
        // Merged but not deleted yet (an agent is busy in it, or it has uncommitted files).
        } else if behind_of.is_some_and(|v| app.merged.contains_key(v)) {
            label_end = p.text_right("merged", label_end, r, 11.5, th().muted, false) - app.px(6.0);
        }
        // A main checkout off the default branch: its branch, muted, after the project's name.
        if let Some(b) = branch {
            let x = t.text_x + p.measure(&label, 13.0, bold || current) + app.px(6.0);
            if x < label_end {
                p.text(b, R { x, w: label_end - x, ..r }, 11.5, th().muted, false);
            }
        }
        RowLook {
            icon,
            icon_color: if current { th().accent } else { th().muted },
            label,
            label_color: if current { th().accent } else { fg },
            bold: bold || current,
            label_end,
        }
    });

    // Reorder drag: the dragged row stays highlighted; a line marks where it lands.
    if let Some(d) = app.drag.as_ref().filter(|d| d.active) {
        if let Some(i) = rows.iter().position(|r| *r == d.row).filter(|i| tree.visible().contains(i)) {
            p.rect(tree.row(d.row.level(), i).bg, th().drag_tint);
        }
        if let Some((_, b, lv)) = &d.target {
            let (b, lv) = (*b, *lv);
            let thick = app.px(2.0);
            let y = (tree.y(b) - thick / 2.0).clamp(tree.area.y, tree.area.y + tree.area.h - thick);
            let t = tree.row(lv, b);
            p.rect(R { x: t.icon.x, y, w: t.bg.x + t.bg.w - t.icon.x, h: thick }, th().accent);
        }
    }
}

/// Agents panel, under the workspace tree: Needs you / Done / Working / Idle sections.
pub(super) fn agents(app: &App, p: &mut Painter) {
    if !dock_panel(app, p, Panel::Agents) {
        return;
    }
    let rows = app.agent_rows();
    panel_header(app, p, app.agents_header(), "Agents", false);
    let tree = app.agents_tree(rows.len());
    if rows.is_empty() {
        let r = R { y: tree.area.y, h: tree.row_h(), ..tree.area };
        p.text("No agents running", R { x: r.x + app.px(12.0), w: r.w - app.px(24.0), ..r }, 12.0, th().faint, false);
        return;
    }
    let focused = app.focused();
    let dd = app.px(7.0);
    for i in tree.visible() {
        let t = tree.row(0, i);
        let r = t.bg;
        let left = r.x + app.px(12.0);
        match rows[i] {
            AgentRow::Gap => {}
            AgentRow::Header(g, n) => {
                let hover = app.agents_hover == Some(i);
                let w = p.text(g.label(), R { x: left, w: t.right - left, ..r }, 11.5, group_color(g), true);
                let folded = app.agent_group_folded(g);
                let c = if hover { th().text } else { th().faint };
                p.text(
                    &if folded { format!("{n} hidden") } else { n.to_string() },
                    R { x: left + w + app.px(6.0), w: app.px(80.0), ..r },
                    11.5,
                    c,
                    false,
                );
            }
            AgentRow::Closed(ci) => {
                let Some(c) = app.closed.get(ci).and_then(|g| g.iter().find(|c| c.cmd.is_some())) else { continue };
                if let Some(bg) = row_bg(false, false, app.agents_hover == Some(i)) {
                    p.rect(r, bg);
                }
                let end = p.text_right(&closed_ago(c.at), t.right, r, 11.0, th().faint, false) - app.px(8.0);
                p.text(&c.label, R { x: left, w: (end - left).max(0.0), ..r }, 13.0, th().muted, false);
            }
            AgentRow::Agent(id) => {
                let Some(pn) = app.panes.get(&id) else { continue };
                let g = app.agent_group(id).unwrap_or(Group::Idle);
                let is_focus = focused == Some(id);
                let bg = row_bg(false, is_focus, app.agents_hover == Some(i));
                if let Some(c) = bg {
                    p.rect(r, c);
                }
                // State on the right. A done agent you're still looking at is Done, though idle.
                let st = if g == Group::Done { State::Done } else { pn.state().unwrap_or(State::Idle) };
                p.state_mark(t.right - dd / 2.0, r.y + r.h / 2.0, dd, st, bg.unwrap_or(th().sidebar));
                let mut end = t.right - dd - app.px(8.0);
                end = p.text_right(&ago(pn.since()), end, r, 11.0, th().faint, false) - app.px(8.0);
                // "location · title": location is the project, or the branch of a linked worktree.
                let place = app.place(&pn.view);
                let dim = g == Group::Idle && !is_focus;
                let left = left + agent_icon(app, p, pn, left, r);
                let w = p.text(
                    &place,
                    R { x: left, w: (end - left).max(0.0), ..r },
                    13.0,
                    if dim { th().muted } else { th().text },
                    false,
                );
                let rest = pn.agent_title().unwrap_or_else(|| pn.kind().to_string());
                let x = left + w + app.px(5.0);
                if end > x {
                    p.text(&format!("· {rest}"), R { x, w: end - x, ..r }, 13.0, th().faint, false);
                }
            }
        }
    }
}

/// Jobs panel, on the right below the explorer: the scheduled jobs, with when they run
/// next and their last run's state; an open job's past runs under it.
pub(super) fn jobs(app: &App, p: &mut Painter) {
    if !dock_panel(app, p, Panel::Jobs) {
        return;
    }
    panel_header(app, p, app.jobs_header(), "Jobs", false);
    // + makes a job in the current folder.
    header_plus(app, p, app.jobs_plus(), Panel::Jobs);
    let rows = app.job_rows();
    let tree = app.jobs_tree(rows.len());
    let now = crate::cron::now();
    let focused = app.focused();
    let dd = app.px(7.0);
    for i in tree.visible() {
        let t = tree.row(0, i);
        let r = t.bg;
        let left = r.x + app.px(12.0);
        let hover = app.jobs_hover == Some(i);
        match &rows[i] {
            JobRow::Error(e) => {
                p.text(e, R { x: left, w: t.right - left, ..r }, 12.0, th().behind, false);
            }
            JobRow::Empty => {
                if let Some(bg) = row_bg(false, false, hover) {
                    p.rect(r, bg);
                }
                let c = if hover { th().text } else { th().faint };
                p.text("No jobs. Click to add one", R { x: left, w: t.right - left, ..r }, 12.0, c, false);
            }
            JobRow::Job(ji) => {
                let Some(j) = app.jobs.get(*ji) else { continue };
                let pane = app.job_pane(&j.name);
                let bg = row_bg(false, pane.is_some() && pane == focused, hover);
                if let Some(c) = bg {
                    p.rect(r, c);
                }
                // The last run's result and, while its tab is open, its state on the right.
                let mut end = result_mark(app, p, &rows[i], &t);
                if let Some(st) = pane.and_then(|id| app.panes[&id].state()) {
                    p.state_mark(end - dd / 2.0, r.y + r.h / 2.0, dd, st, bg.unwrap_or(th().sidebar));
                    end -= dd + app.px(8.0);
                }
                let next = match app.job_next(j) {
                    _ if !j.enabled => "off".to_string(),
                    Some(at) => crate::cron::when(at, now),
                    None => "never".to_string(),
                };
                end = p.text_right(&next, end, r, 11.0, th().faint, false) - app.px(8.0);
                // A chevron, like the git panel's sections: the job's runs open or closed under it.
                // A job that hasn't run has nothing to open.
                let open = app.jobs_open.contains(&j.name);
                if open || !app.job_past(*ji).is_empty() {
                    let chev = if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT };
                    p.icon(chev, t.icon, if hover { th().text } else { th().muted });
                }
                let c = if j.enabled { th().text } else { th().muted };
                let x = t.text_x;
                p.text(&j.name, R { x, w: (end - x).max(0.0), ..r }, 13.0, c, false);
            }
            JobRow::Run(ji, k) => {
                let Some(run) = app.job_past(*ji).get(*k) else { continue };
                let pane = run.pane.filter(|id| app.panes.contains_key(id));
                let bg = row_bg(false, pane.is_some() && pane == focused, hover);
                if let Some(c) = bg {
                    p.rect(r, c);
                }
                let mut end = result_mark(app, p, &rows[i], &t);
                if let Some(st) = pane.and_then(|id| app.panes[&id].state()) {
                    p.state_mark(end - dd / 2.0, r.y + r.h / 2.0, dd, st, bg.unwrap_or(th().sidebar));
                    end -= dd + app.px(8.0);
                } else if run.error.is_some() {
                    end = p.text_right("failed", end, r, 11.0, th().behind, false) - app.px(8.0);
                } else if pane.is_none() && run.log.is_none() && run.results.is_empty() {
                    end = p.text_right("no log", end, r, 11.0, th().faint, false) - app.px(8.0);
                }
                let x = t.text_x;
                let c = if hover || pane.is_some() { th().text } else { th().muted };
                let label = crate::cron::when(run.at, now);
                p.text(&label, R { x, w: (end - x).max(0.0), ..r }, 12.0, c, false);
            }
            JobRow::More(ji) => {
                let Some(j) = app.jobs.get(*ji) else { continue };
                if let Some(bg) = row_bg(false, false, hover) {
                    p.rect(r, bg);
                }
                let older = app.job_past(*ji).len().saturating_sub(crate::jobs::SHOWN);
                let label = if app.jobs_all.contains(&j.name) {
                    "Show fewer".to_string()
                } else {
                    format!("{older} older {}", if older == 1 { "run" } else { "runs" })
                };
                let x = t.text_x;
                let c = if hover { th().text } else { th().faint };
                p.text(&label, R { x, w: (t.right - x).max(0.0), ..r }, 12.0, c, false);
            }
        }
    }
}

/// A jobs row's result mark, at its right end, when its run handed over a result. Where the
/// rest of the row ends.
fn result_mark(app: &App, p: &mut Painter, row: &JobRow, t: &TreeRow) -> f32 {
    if app.row_results(row).is_none() {
        return t.right;
    }
    let r = app.jobs_result_icon(t);
    p.icon_pt(&icons::ARROW_UP_RIGHT, r, th().accent, crate::app::LINK_PT);
    r.x - app.px(8.0)
}

fn folder(open: bool) -> &'static Icon {
    if open {
        &icons::FOLDER_OPEN
    } else {
        &icons::FOLDER
    }
}

/// File explorer on the right: the same tree as the sidebar, with file-type icons and git status colors.
pub(super) fn files(app: &App, p: &mut Painter) {
    let Some(e) = app.explorer() else { return };
    if !dock_panel(app, p, Panel::Files) {
        return;
    }
    panel_header(app, p, app.files_header(), "Files", app.focus == Focus::Files);
    let levels: Vec<usize> = e.entries.iter().map(|en| en.depth).collect();
    let focused = app.focus == Focus::Files;
    let bg = |i: usize| row_bg(i == e.sel && focused, i == e.sel, app.files_hover == Some(i));
    let active_parent = e.parent(e.sel);
    draw_tree(
        app,
        p,
        app.files_tree(),
        &levels,
        bg,
        |start| active_parent == Some(start),
        |p, i, t| {
            let en = &e.entries[i];
            let git = e.git(&en.path);
            let label_color = git.map_or(th().text, git_color);
            // Symlinks: Zed's arrow at indicator size on the right, in the label's color.
            let mut label_end = t.right;
            if en.link.is_some() {
                let r = app.files_link_icon(t);
                p.icon_pt(&icons::ARROW_UP_RIGHT, r, label_color, crate::app::LINK_PT);
                label_end = r.x - app.px(4.0);
            }
            // Being renamed: an edit field over the row, the icon following the typed name.
            if let Some(pr) = app.prompt.as_ref().filter(|_| app.renaming() == Some(en.path.as_path())) {
                p.rect(t.bg, th().accent);
                p.rect(t.bg.inset(app.hairline()), th().sidebar);
                prompt_caret(app, p, pr, t.text_x, t.bg, 13.0, t.right);
                return RowLook {
                    icon: if en.dir { folder(e.open.contains(&en.path)) } else { icons::files::for_name(&pr.input) },
                    icon_color: th().muted,
                    label: pr.input.clone(),
                    label_color: th().text,
                    bold: false,
                    label_end: t.right - app.px(4.0),
                };
            }
            RowLook {
                icon: if en.dir { folder(e.open.contains(&en.path)) } else { icons::files::for_name(&en.name) },
                icon_color: if git == Some(FileState::Ignored) { th().faint } else { th().muted },
                label: en.name.clone(),
                label_color,
                bold: en.depth == 0,
                label_end,
            }
        },
    );
}
