//! 「运行配置」标签的列表和工具栏；右侧输出由终端网格绘制。

use super::*;
use crate::app::terminal::services::ServiceHit;
use crate::theme::TREE_ROW;

/// 绘制「运行配置」标签页的左侧配置列表、可拖拽分隔线、右侧控制工具栏及未运行空状态提示。
pub(super) fn draw_services(app: &mut App, frame: &mut Frame<'_>) {
    let Some(services) = app.terminal.services() else {
        return;
    };
    let (list, divider, toolbar) = services.parts(app.terminal_whole_card());
    let p = &*app.palette;
    let mut hits = Vec::new();
    let hovered = |hit| app.pointer.hover == Hover::TerminalHeader(HeaderHit::Service(hit));

    let line = if app.active_terminal_split().is_some() {
        p.accent
    } else {
        p.border
    };
    frame.rect(divider, line);
    frame.rect(
        Rect::new(toolbar.x, toolbar.bottom() - 1.0, toolbar.w, 1.0),
        p.separator,
    );

    let edit = Rect::new(list.x, list.y, list.w, TREE_ROW.min(list.h));
    draw_button(frame, p, edit, list, hovered(ServiceHit::Edit), false);
    let edit_label = t!("cmd-edit-run-configurations");
    let name = ellipsize(frame, edit_label, app.fonts.ui, (edit.w - 16.0).max(0.0));
    ui_text(frame, app, edit.x + 8.0, edit, &name, p.text_muted, edit);
    hits.push((edit, HeaderHit::Service(ServiceHit::Edit)));

    let rows = Rect::new(list.x, edit.bottom(), list.w, list.h - edit.h);
    let entries = app
        .run
        .list
        .iter()
        .enumerate()
        .filter(|(_, entry)| !winc_backend::is_remote(&entry.folder));
    let count = entries.clone().count();
    let scroll = services
        .scroll
        .min((count as f32 * TREE_ROW - rows.h).max(0.0));
    let mut y = rows.y - scroll;
    let current = app.service_entry();
    for (index, entry) in entries {
        let row = Rect::new(rows.x + 4.0, y, (rows.w - 8.0).max(0.0), TREE_ROW);
        y += TREE_ROW;
        let clip = row.intersect(rows);
        if clip.h <= 0.0 {
            continue;
        }
        let hit = ServiceHit::Select(index);
        let selected = current == Some(entry);
        if selected || hovered(hit) {
            let fill = if selected { p.tab_fill } else { p.hover };
            frame.rect_clipped(row, RADIUS_ROW, fill, clip);
        }
        let running = app.service_running(entry);
        let color = if running { p.git_added } else { p.text_dim };
        let dot = Rect::new(row.x + 6.0, row.y + (row.h - 6.0) / 2.0, 6.0, 6.0);
        frame.rect_clipped(dot, 3.0, color, clip);
        let label = app.service_label(entry);
        let name = ellipsize(frame, &label, app.fonts.ui, (row.w - 24.0).max(0.0));
        ui_text(frame, app, row.x + 18.0, row, &name, p.text, clip);
        hits.push((clip, HeaderHit::Service(hit)));
    }

    let message = if let Some(entry) = current {
        let running = app.service_running(entry);
        let width = BUTTON.min(toolbar.w / 2.0);
        let start = Rect::new(toolbar.right() - 2.0 * width, toolbar.y, width, toolbar.h);
        let stop = Rect::new(start.right(), toolbar.y, width, toolbar.h);
        let label = ellipsize(
            frame,
            &entry.config.name,
            app.fonts.ui,
            (start.x - toolbar.x - 12.0).max(0.0),
        );
        let title = Rect::new(toolbar.x, toolbar.y, start.x - toolbar.x, toolbar.h);
        ui_text(frame, app, title.x + 8.0, title, &label, p.text, title);
        draw_button(frame, p, start, toolbar, hovered(ServiceHit::Start), false);
        if running {
            icons::refresh(frame, center(start), p.git_added, toolbar);
        } else {
            icons::play(frame, center(start), p.git_added, toolbar);
        }
        hits.push((start, HeaderHit::Service(ServiceHit::Start)));
        draw_button(
            frame,
            p,
            stop,
            toolbar,
            running && hovered(ServiceHit::Stop),
            false,
        );
        icons::stop(
            frame,
            center(stop),
            if running { p.error } else { p.text_dim },
            toolbar,
        );
        if running {
            hits.push((stop, HeaderHit::Service(ServiceHit::Stop)));
        }
        services
            .output(entry)
            .is_none()
            .then(|| t!("terminal-services-no-output"))
    } else if app.editor.root().is_some_and(winc_backend::is_remote) {
        Some(t!("terminal-run-remote"))
    } else {
        Some(t!("terminal-services-no-configs"))
    };
    let grid = app.terminal_grid();
    if let Some(message) = message.filter(|_| app.terminal.error.is_none() && grid.w > 0.0) {
        let font = Font::ui(app.fonts.ui);
        let lines = crate::layout::wrap_text(message, grid.w, |part| frame.measure(font, part));
        for (index, line) in lines.into_iter().enumerate() {
            let row = Rect::new(
                grid.x,
                grid.y + 8.0 + index as f32 * TREE_ROW,
                grid.w,
                TREE_ROW,
            );
            ui_text(
                frame,
                app,
                row.x,
                row,
                line,
                p.text_dim,
                row.intersect(grid),
            );
        }
    }
    app.hits.terminal.extend(hits);
}
