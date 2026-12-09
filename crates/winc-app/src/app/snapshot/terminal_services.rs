//! 「运行配置」标签的离屏交互测试。

use super::*;
use crate::app::input::context_menu::{MenuCommand, MenuEntry};
use crate::app::terminal::services::ServiceHit;
use crate::app::terminal::{HeaderHit, run::RunButton};

fn hit_center(app: &mut App, hit: HeaderHit) -> Option<(f32, f32)> {
    paint(app);
    let (rect, _) = app.hits.terminal.iter().find(|(_, h)| *h == hit)?;
    Some((rect.x + rect.w / 2.0, rect.y + rect.h / 2.0))
}

fn service_button(app: &mut App, hit: ServiceHit) -> Option<(f32, f32)> {
    hit_center(app, HeaderHit::Service(hit))
}

fn setup(name: &str) -> (App, PathBuf) {
    let dir = sample_folder(name);
    std::fs::create_dir_all(dir.join(".winc")).unwrap();
    std::fs::write(
        dir.join(".winc/run.json"),
        r#"{"configurations":[
            {"name":"api","command":"cargo run","args":["--release"]},
            {"name":"web","command":"npm run dev"}
        ]}"#,
    )
    .unwrap();
    let mut app = app_with(&dir.join("short.rs"), false);
    app.config.terminal_enabled = Some(true);
    app.terminal.primary.open = true;
    app.terminal.height = 300.0;
    app.relayout();
    (app, dir)
}

fn open_from_menu(app: &mut App) {
    let menu = hit_center(app, HeaderHit::ShellMenu).expect("「+」旁的下拉菜单");
    click(app, menu);
    let entries = &app.overlays.context_menu.as_ref().unwrap().entries;
    assert!(entries.contains(&MenuEntry::Item(MenuCommand::OpenRunServices, true)));
    app.run_menu_command(MenuCommand::OpenRunServices);
}

#[test]
fn shell_menu_opens_one_services_tab_and_refocuses_it_after_moves() {
    let (mut app, dir) = setup("services-move");
    open_from_menu(&mut app);
    assert_eq!(app.terminal.tab_count(), 1);
    let id = app.terminal.active_tab().unwrap().id;
    assert!(app.terminal.tab().is_none(), "尚未启动任何配置");
    assert!(service_button(&mut app, ServiceHit::Start).is_some());
    assert!(service_button(&mut app, ServiceHit::Stop).is_none());

    let web = service_button(&mut app, ServiceHit::Select(1)).unwrap();
    click(&mut app, web);
    assert_eq!(app.service_entry().unwrap().config.name, "web");
    assert_eq!(app.run.current().unwrap().config.name, "api");
    assert!(hit_center(&mut app, HeaderHit::Run(RunButton::Menu)).is_some());

    let divider = app.terminal_pane_dividers()[0];
    let y = divider.y + divider.h / 2.0;
    app.on_mouse_move(divider.x, y);
    app.on_mouse_down(MouseButton::Left);
    app.on_mouse_move(divider.x + 54.0, y);
    app.on_mouse_up(MouseButton::Left);
    assert!(app.terminal_pane_dividers()[0].x > divider.x);

    open_from_menu(&mut app);
    assert_eq!(app.terminal.tab_count(), 1);
    assert_eq!(app.terminal.active_tab().unwrap().id, id);
    assert_eq!(app.service_entry().unwrap().config.name, "web");

    app.move_terminal_to_other_dock();
    paint(&mut app);
    assert!(app.terminal_group_right());
    assert_eq!(app.terminal.active_tab().unwrap().id, id);
    assert_eq!(app.service_entry().unwrap().config.name, "web");
    app.toggle_terminal_maximized();
    assert!(app.terminal.fullscreen_dock().is_some());
    app.toggle_terminal_maximized();
    app.move_terminal_to_editor();
    paint(&mut app);
    let document = app.terminal.editor_document().unwrap();
    assert_eq!(app.editor.active().unwrap().id, document);
    assert_eq!(app.service_entry().unwrap().config.name, "web");
    assert!(service_button(&mut app, ServiceHit::Start).is_some());

    app.ensure_terminal_panel_group();
    app.set_terminal_open(true);
    app.relayout();
    paint(&mut app);
    let card = app.terminal_dock_card(crate::app::terminal::Dock::Primary);
    let hits = app.terminal_hits_at(card.x + card.w / 2.0, card.y + 4.0);
    let &(menu, _) = hits
        .iter()
        .find(|(_, hit)| *hit == HeaderHit::ShellMenu)
        .unwrap();
    click(&mut app, (menu.x + menu.w / 2.0, menu.y + menu.h / 2.0));
    app.run_menu_command(MenuCommand::OpenRunServices);
    assert_eq!(app.editor.active().unwrap().id, document);
    assert_eq!(app.terminal.tab_count(), 1);
    assert_eq!(app.service_entry().unwrap().config.name, "web");
    let _ = std::fs::remove_dir_all(dir);
}

/// 用真实的辅助进程验证内嵌输出和重跑。先构建 `winc-pty`，再用 `WINC_PTY` 指向它。
#[test]
#[ignore = "需要真实的辅助进程，手动运行"]
fn services_run_in_a_real_terminal() {
    use std::time::{Duration, Instant};

    let (mut app, dir) = setup("services-real");
    let sleep = if cfg!(windows) {
        app.config.terminal_shell = Some("powershell.exe".into());
        "Start-Sleep -Seconds 20"
    } else {
        app.config.terminal_shell = Some("/bin/sh".into());
        "sleep 20"
    };
    let file = format!(
        r#"{{"configurations":[
            {{"name":"api","command":"echo API_READY; {sleep}"}},
            {{"name":"web","command":"echo WEB_READY; {sleep}"}}
        ]}}"#
    );
    std::fs::write(dir.join(".winc/run.json"), file).unwrap();
    open_from_menu(&mut app);

    let wait = |app: &mut App, done: &dyn Fn(&App) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !done(app) {
            assert!(app.terminal.error.is_none(), "{:?}", app.terminal.error);
            assert!(Instant::now() < deadline, "等候运行配置的终端输出超时");
            std::thread::sleep(Duration::from_millis(15));
            app.poll_terminal();
            paint(app);
            app.after_terminal_frame();
        }
    };
    let has_line = |text: &'static str| {
        move |app: &App| {
            app.terminal
                .tab()
                .is_some_and(|tab| tab.rows.iter().any(|line| line.trimmed() == text))
        }
    };

    let api = service_button(&mut app, ServiceHit::Select(0)).unwrap();
    double_click(&mut app, api);
    wait(&mut app, &has_line("API_READY"));
    let first = app.terminal.tab().unwrap().id;
    let web = service_button(&mut app, ServiceHit::Select(1)).unwrap();
    double_click(&mut app, web);
    wait(&mut app, &has_line("WEB_READY"));
    assert_eq!(app.terminal.tab_count(), 1);

    let stop = service_button(&mut app, ServiceHit::Stop).unwrap();
    click(&mut app, stop);
    wait(&mut app, &|app| {
        !app.service_running(app.service_entry().unwrap())
    });
    assert!(has_line("WEB_READY")(&app));
    click(&mut app, api);
    assert!(has_line("API_READY")(&app));
    let rerun = service_button(&mut app, ServiceHit::Start).unwrap();
    click(&mut app, rerun);
    wait(&mut app, &|app| {
        app.terminal.tab().is_some_and(|tab| tab.id != first) && has_line("API_READY")(app)
    });
    app.close_terminal_tab(app.terminal.active);
    assert_eq!(app.terminal.tab_count(), 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn service_commands_and_output_follow_the_selected_configuration() {
    use winc_pty::protocol::{FromHelper, ToHelper};

    let (mut app, dir) = setup("services-output");
    let log = app.attach_recording_helper(&dir);
    app.new_terminal_tab();
    app.run_current_config();
    let legacy = app.terminal.tab().unwrap().id;
    open_from_menu(&mut app);
    let external_tabs = app.terminal.tab_count();
    let api = service_button(&mut app, ServiceHit::Select(0)).unwrap();
    double_click(&mut app, api);
    let first = app.terminal.tab().unwrap().id;
    assert_ne!(first, legacy);
    assert_eq!(app.terminal.tab_count(), external_tabs);
    assert!(service_button(&mut app, ServiceHit::Stop).is_some());

    let size = app.terminal_size();
    let mut term = winc_pty::Terminal::new(usize::from(size.cols), usize::from(size.rows), 100);
    term.feed(b"api output");
    app.terminal_message(FromHelper::Frame {
        tab: first,
        frame: term.take_frame().unwrap(),
    });
    assert_eq!(app.terminal.tab().unwrap().rows[0].trimmed(), "api output");

    let web = service_button(&mut app, ServiceHit::Select(1)).unwrap();
    click(&mut app, web);
    assert_eq!(app.service_entry().unwrap().config.name, "web");
    assert!(app.terminal.tab().is_none());
    assert!(service_button(&mut app, ServiceHit::Stop).is_none());
    let start = service_button(&mut app, ServiceHit::Start).unwrap();
    click(&mut app, start);
    let web_id = app.terminal.tab().unwrap().id;
    let stop = service_button(&mut app, ServiceHit::Stop).unwrap();
    click(&mut app, stop);
    app.terminal_message(FromHelper::Exited {
        tab: web_id,
        code: 129,
    });
    assert!(service_button(&mut app, ServiceHit::Stop).is_none());

    app.pointer.last_click = None;
    click(&mut app, api);
    assert_eq!(app.terminal.tab().unwrap().rows[0].trimmed(), "api output");
    app.terminal_input(b"status\n".to_vec());
    app.clear_terminal();
    app.pointer.last_click = None;
    double_click(&mut app, api);
    assert_eq!(app.terminal.tab().unwrap().id, first);
    app.terminal_message(FromHelper::Exited {
        tab: first,
        code: 129,
    });
    let rerun = app.terminal.tab().unwrap().id;
    assert_ne!(rerun, first);
    assert_eq!(app.terminal.tab_count(), external_tabs);

    let index = app.terminal.active;
    app.close_terminal_tab(index);
    assert_eq!(app.terminal.tab_count(), external_tabs - 1);
    let sent = app.sent_to_helper(&log);
    for (tab, command) in [
        (first, "cargo run --release"),
        (web_id, "npm run dev"),
        (rerun, "cargo run --release"),
    ] {
        assert!(
            sent.iter()
                .any(|msg| matches!(msg, ToHelper::Spawn { tab: id, args, .. }
            if *id == tab && args.last().is_some_and(|arg| arg == command.as_bytes())))
        );
        assert!(
            sent.iter()
                .any(|msg| matches!(msg, ToHelper::Close { tab: id } if *id == tab))
        );
    }
    for tab in [first, web_id] {
        assert!(
            sent.iter()
                .any(|msg| matches!(msg, ToHelper::Stop { tab: id } if *id == tab))
        );
    }
    assert!(
        sent.iter()
            .any(|msg| matches!(msg, ToHelper::Input { tab, bytes, .. }
        if *tab == first && bytes == b"status\n"))
    );
    assert!(
        sent.iter()
            .any(|msg| matches!(msg, ToHelper::Clear { tab } if *tab == first))
    );
    assert!(app.run_config_running());
    assert!(!sent.iter().any(
        |msg| matches!(msg, ToHelper::Stop { tab } | ToHelper::Close { tab } if *tab == legacy)
    ));
    let _ = std::fs::remove_dir_all(dir);
}
