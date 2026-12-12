//! 通过提交视图的菜单和表单操作更改列表，并验证仓库中的持久化和提交结果。

use std::collections::HashSet;
use std::process::Command;

use super::*;
use crate::app::input::context_menu::MenuTarget;
use crate::app::{CommitGroup, CommitTarget, MenuCommand};
use crate::keymap::Action;
use crate::layout::DialogPart;
use winc_config::Json;

const METADATA: &str = ".winc/changelists.json";

fn git_in(root: &Path, args: &[&str]) {
    let _ = git_text(root, args);
}

/// 只用本地 Git 命令建立仓库，Windows 和 Unix 共用同一组离屏测试。
fn make_repo(root: &Path) {
    git_in(root, &["init", "-q", "-b", "main"]);
    git_in(root, &["config", "user.name", "Winc"]);
    git_in(root, &["config", "user.email", "test@example.com"]);
    git_in(root, &["config", "commit.gpgSign", "false"]);
    std::fs::write(root.join(".git/info/exclude"), "/.winc/changelists.json\n").unwrap();
    git_in(root, &["add", "-A"]);
    git_in(root, &["commit", "-qm", "First"]);
    std::fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(root.join("src/new.rs"), "\n").unwrap();
}

fn open_git_app(root: &Path) -> App {
    let mut app = app_with(root, false);
    app.config.git_path = Some(git_program().to_string_lossy().into_owned());
    app.trash = delete_for_test;
    app.settings_toggle(Setting::GitModule);
    assert!(app.git.status.is_some(), "{:?}", app.git.problem);
    app
}

fn git_app(name: &str) -> Option<(App, PathBuf)> {
    if !Command::new(git_program())
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success())
    {
        assert!(std::env::var_os("CI").is_none(), "CI 上必须能运行 git");
        eprintln!("跳过：无法运行 git");
        return None;
    }
    let root = search_folder(name);
    make_repo(&root);
    Some((open_git_app(&root), root))
}

fn choose_in_branch_menu(app: &mut App, command: MenuCommand) {
    app.open_context_menu(MenuTarget::CommitMore, (0.0, 0.0));
    app.run_menu_command(command);
}

fn git_wait(app: &mut App, done: impl Fn(&App) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !done(app) {
        assert!(std::time::Instant::now() < deadline, "Git 操作未完成");
        app.poll_commit();
        app.poll_git();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn metadata(root: &Path) -> Json {
    Json::parse(&std::fs::read_to_string(root.join(METADATA)).unwrap()).unwrap()
}

fn list_id(data: &Json, name: &str) -> Option<u32> {
    data.get("changelists")?
        .as_array()?
        .iter()
        .find_map(|list| {
            (list.get("name")?.as_str()? == name)
                .then(|| list.get("id")?.as_str()?.parse().ok())
                .flatten()
        })
}

fn active(data: &Json) -> u32 {
    data.get("active_id")
        .unwrap()
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
}

fn git_text(root: &Path, args: &[&str]) -> String {
    let result = Command::new(git_program())
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{:?}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap().trim().to_owned()
}

fn row_at(app: &mut App, target: CommitTarget) -> (f32, f32) {
    paint(app);
    let rect = app
        .hits
        .commit
        .iter()
        .find(|(_, hit)| *hit == target)
        .unwrap()
        .0;
    (rect.x + rect.w * 0.5, rect.y + rect.h * 0.5)
}

fn group_menu(app: &mut App, group: CommitGroup, id: u32) {
    let at = row_at(app, CommitTarget::Group(group));
    right_click(app, at);
    assert_eq!(
        app.overlays.context_menu.as_ref().unwrap().target,
        MenuTarget::Changelist(id)
    );
}

fn file_target(app: &App, path: &Path, check: bool) -> CommitTarget {
    let index = app
        .git
        .status
        .as_ref()
        .unwrap()
        .entries
        .iter()
        .position(|e| e.path == path)
        .unwrap();
    if check {
        CommitTarget::Check(index)
    } else {
        CommitTarget::File(index)
    }
}

fn right_click_file(app: &mut App, path: &Path) {
    let target = file_target(app, path, false);
    let at = row_at(app, target);
    right_click(app, at);
}

fn check_file(app: &mut App, path: &Path) {
    let target = file_target(app, path, true);
    let at = row_at(app, target);
    click(app, at);
}

fn check_group(app: &mut App, group: CommitGroup) {
    let at = row_at(app, CommitTarget::GroupCheck(group));
    click(app, at);
}

fn submit_list(app: &mut App, name: &str, comment: &str, active: bool) {
    assert!(app.overlays.form_dialog.is_some());
    app.edit_field(|field| {
        field.set_text(name);
        true
    });
    app.form_focus_move(false);
    app.edit_field(|field| {
        field.set_text(comment);
        true
    });
    if active {
        app.form_focus_move(false);
        assert_eq!(
            app.overlays.form_dialog.as_ref().unwrap().focus,
            DialogPart::Checkout
        );
        app.form_activate();
    }
    app.submit_form_dialog();
    assert!(app.overlays.form_dialog.is_none());
}

fn rendered_groups(app: &mut App) -> Vec<CommitGroup> {
    paint(app);
    app.hits
        .commit
        .iter()
        .filter_map(|&(_, hit)| match hit {
            CommitTarget::Group(group) => Some(group),
            _ => None,
        })
        .collect()
}

fn assert_group_files(app: &App, group: CommitGroup, files: &[&Path]) {
    let rows = app.commit_rows();
    let status = app.git.status.as_ref().unwrap();
    let actual: HashSet<&Path> = rows
        .group(group)
        .iter()
        .map(|&i| status.entries[i].path.as_path())
        .collect();
    assert_eq!(actual, files.iter().copied().collect());
}

fn checkbox(app: &App, group: CommitGroup) -> Option<bool> {
    app.git
        .commit
        .group_state(app.git.status.as_ref().unwrap(), group)
}

#[test]
fn changelist_lifecycle_survives_staging_and_reopening() {
    let Some((mut app, root)) = git_app("git-changelist-lifecycle") else {
        return;
    };
    app.run_action(Action::ShowCommit);
    let default = list_id(&metadata(&root), "Changes").unwrap();
    assert_eq!(active(&metadata(&root)), default);
    group_menu(&mut app, CommitGroup::Changes, default);
    assert!(menu_commands(&app).contains(&(MenuCommand::ChangelistDelete(default), false)));
    app.run_menu_command(MenuCommand::ChangelistNew);
    submit_list(&mut app, "Task", "", true);

    let task = list_id(&metadata(&root), "Task").unwrap();
    let group = CommitGroup::Changelist(task);
    assert_eq!(active(&metadata(&root)), task);
    assert!(rendered_groups(&mut app).contains(&group));
    assert_group_files(&app, group, &[]);

    // 暂存一个之前未跟踪的文件，使其成为新出现的已跟踪改动。
    git_in(&root, &["add", "src/new.rs"]);
    app.git_refresh();
    let new = root.join("src/new.rs");
    let main = root.join("src/main.rs");
    assert_group_files(&app, group, &[&new]);
    assert_group_files(&app, CommitGroup::Changes, &[&main]);
    assert_eq!(checkbox(&app, group), None);
    assert_eq!(checkbox(&app, CommitGroup::Changes), None);

    group_menu(&mut app, group, task);
    app.run_menu_command(MenuCommand::ChangelistEdit(task));
    submit_list(&mut app, "Renamed", "Task draft", false);
    assert_eq!(list_id(&metadata(&root), "Renamed"), Some(task));
    assert_eq!(app.git.commit.message.text(), "");
    check_group(&mut app, group);
    assert_eq!(app.git.commit.message.text(), "Task draft");

    let saved = std::fs::read(root.join(METADATA)).unwrap();
    choose_in_branch_menu(&mut app, MenuCommand::CommitStagingArea);
    assert!(!rendered_groups(&mut app).contains(&group));
    app.open_context_menu(MenuTarget::CommitMore, (0.0, 0.0));
    assert!(
        !menu_commands(&app)
            .iter()
            .any(|(c, _)| *c == MenuCommand::ChangelistNew)
    );
    choose_in_branch_menu(&mut app, MenuCommand::CommitChangeList);
    assert!(rendered_groups(&mut app).contains(&group));
    assert_eq!(std::fs::read(root.join(METADATA)).unwrap(), saved);

    drop(app);
    let mut app = open_git_app(&root);
    app.run_action(Action::ShowCommit);
    assert_group_files(&app, group, &[&new]);
    assert_eq!(checkbox(&app, group), None);
    assert_eq!(app.git.commit.message.text(), "");
    check_group(&mut app, group);
    assert_eq!(app.git.commit.message.text(), "Task draft");
    group_menu(&mut app, CommitGroup::Changes, default);
    app.run_menu_command(MenuCommand::ChangelistActive(default));
    assert_eq!(checkbox(&app, group), Some(true));
    assert_eq!(checkbox(&app, CommitGroup::Changes), None);
    group_menu(&mut app, group, task);
    app.run_menu_command(MenuCommand::ChangelistActive(task));
    group_menu(&mut app, group, task);
    app.run_menu_command(MenuCommand::ChangelistDelete(task));
    assert_group_files(&app, CommitGroup::Changes, &[&new, &main]);
    assert_eq!(active(&metadata(&root)), default);
    assert_eq!(list_id(&metadata(&root), "Renamed"), None);
    let other = search_folder("git-changelist-isolated");
    make_repo(&other);
    git_in(&other, &["add", "-A"]);
    git_in(&other, &["commit", "-qm", "clean repository"]);
    let mut other_app = open_git_app(&other);
    other_app.run_action(Action::ShowCommit);
    let isolated = metadata(&other);
    assert_eq!(list_id(&isolated, "Renamed"), None);
    assert_eq!(rendered_groups(&mut other_app), [CommitGroup::Changes]);
    assert_eq!(Some(active(&isolated)), list_id(&isolated, "Changes"));
    let _ = std::fs::remove_dir_all(&other);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn changelist_multi_move_tri_state_and_selective_commit() {
    let Some((mut app, root)) = git_app("git-changelist-partial") else {
        return;
    };
    app.run_action(Action::ShowCommit);
    let main = root.join("src/main.rs");
    let new = root.join("src/new.rs");
    let left = root.join("left.txt");
    std::fs::write(&left, "leave this change").unwrap();
    app.git_refresh();
    assert_group_files(&app, CommitGroup::Untracked, &[&new, &left]);

    // 在文件的移动菜单中新建列表，同时移入选区内一个已跟踪和一个未跟踪的文件。
    app.select_commit_files(vec![main.clone(), new.clone()]);
    right_click_file(&mut app, &new);
    assert!(menu_commands(&app).contains(&(MenuCommand::ChangelistNewForFiles, true)));
    app.run_menu_command(MenuCommand::ChangelistNewForFiles);
    submit_list(&mut app, "Task", "Commit the task", true);
    let task = list_id(&metadata(&root), "Task").unwrap();
    let group = CommitGroup::Changelist(task);
    assert_group_files(&app, group, &[&main, &new]);
    assert_group_files(&app, CommitGroup::Untracked, &[&left]);
    assert_eq!(checkbox(&app, group), None);

    // 移动会保留选区，先点选另一行，再单独勾选一个文件验证三态切换。
    let target = file_target(&app, &left, false);
    let at = row_at(&mut app, target);
    click(&mut app, at);
    check_file(&mut app, &new);
    assert_eq!(checkbox(&app, group), Some(false));
    check_group(&mut app, group);
    assert_eq!(checkbox(&app, group), Some(true));
    check_group(&mut app, group);
    assert_eq!(checkbox(&app, group), None);
    check_group(&mut app, group);

    // 另一个列表有改动，但默认未勾选，提交后不受影响。
    choose_in_branch_menu(&mut app, MenuCommand::ChangelistNew);
    submit_list(&mut app, "Next", "", false);
    let next = list_id(&metadata(&root), "Next").unwrap();
    right_click_file(&mut app, &left);
    assert!(menu_commands(&app).contains(&(MenuCommand::ChangelistMove(next), true)));
    app.run_menu_command(MenuCommand::ChangelistMove(next));
    assert_eq!(checkbox(&app, CommitGroup::Changelist(next)), None);
    assert_eq!(app.git.commit.message.text(), "Commit the task");
    app.git_commit();
    git_wait(&mut app, |app| !app.git.commit.busy);
    assert_eq!(
        git_text(&root, &["log", "-1", "--format=%s"]),
        "Commit the task"
    );
    assert_eq!(
        git_text(
            &root,
            &["diff-tree", "--no-commit-id", "--name-only", "-r", "HEAD"]
        ),
        "src/main.rs\nsrc/new.rs"
    );
    assert_eq!(git_text(&root, &["status", "--porcelain"]), "?? left.txt");
    let data = metadata(&root);
    assert_eq!(list_id(&data, "Task"), None);
    assert_eq!(list_id(&data, "Next"), Some(next));
    assert_eq!(Some(active(&data)), list_id(&data, "Changes"));
    assert_eq!(data.get("paths").unwrap().as_object().unwrap().len(), 1);

    // 下次可同时提交手动勾选的默认列表改动与非 Active 列表。
    std::fs::write(&main, "// follow-up\n").unwrap();
    app.git_refresh();
    check_group(&mut app, CommitGroup::Changes);
    check_group(&mut app, CommitGroup::Changelist(next));
    app.git.commit.message.set_text("Commit across lists");
    app.git_commit();
    git_wait(&mut app, |app| !app.git.commit.busy);
    assert_eq!(
        git_text(
            &root,
            &["diff-tree", "--no-commit-id", "--name-only", "-r", "HEAD"]
        ),
        "left.txt\nsrc/main.rs"
    );
    assert!(git_text(&root, &["status", "--porcelain"]).is_empty());
    assert_eq!(list_id(&metadata(&root), "Next"), None);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn changelist_conflicts_are_listed_first_and_reassigned_after_resolution() {
    let Some((mut app, root)) = git_app("git-changelist-conflict") else {
        return;
    };
    app.run_action(Action::ShowCommit);
    choose_in_branch_menu(&mut app, MenuCommand::ChangelistNew);
    submit_list(&mut app, "Resolution", "", true);
    let id = list_id(&metadata(&root), "Resolution").unwrap();
    let group = CommitGroup::Changelist(id);
    let main = root.join("src/main.rs");
    git_in(&root, &["add", "src/main.rs"]);
    git_in(&root, &["commit", "-qm", "main change"]);
    git_in(&root, &["checkout", "-qb", "side", "HEAD^"]);
    std::fs::write(&main, "// incompatible change\n").unwrap();
    git_in(&root, &["add", "src/main.rs"]);
    git_in(&root, &["commit", "-qm", "side change"]);
    git_in(&root, &["checkout", "-q", "main"]);
    let merge = Command::new(git_program())
        .arg("-C")
        .arg(&root)
        .args(["merge", "side"])
        .output()
        .unwrap();
    assert_eq!(merge.status.code(), Some(1));
    app.git_refresh();
    assert_eq!(
        rendered_groups(&mut app).first(),
        Some(&CommitGroup::Conflicts)
    );
    assert_group_files(&app, CommitGroup::Conflicts, &[&main]);
    assert_group_files(&app, group, &[]);
    assert!(
        metadata(&root)
            .get("paths")
            .unwrap()
            .as_object()
            .unwrap()
            .is_empty()
    );

    std::fs::write(&main, "// resolution\n").unwrap();
    git_in(&root, &["add", "src/main.rs"]);
    app.git_refresh();
    assert!(!rendered_groups(&mut app).contains(&CommitGroup::Conflicts));
    assert_group_files(&app, group, &[&main]);
    assert_eq!(checkbox(&app, group), None);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn changelist_group_rollback_only_touches_its_members() {
    let Some((mut app, root)) = git_app("git-changelist-rollback") else {
        return;
    };
    app.run_action(Action::ShowCommit);
    choose_in_branch_menu(&mut app, MenuCommand::ChangelistNew);
    submit_list(&mut app, "Rollback", "", false);
    let id = list_id(&metadata(&root), "Rollback").unwrap();
    let group = CommitGroup::Changelist(id);
    let new = root.join("src/new.rs");
    let main = root.join("src/main.rs");
    right_click_file(&mut app, &new);
    app.run_menu_command(MenuCommand::ChangelistMove(id));
    assert_group_files(&app, group, &[&new]);
    group_menu(&mut app, group, id);
    app.run_menu_command(MenuCommand::ChangelistRollback(id));
    git_wait(&mut app, |_| !new.exists());
    app.git_refresh();
    assert_eq!(git_text(&root, &["status", "--porcelain"]), "M src/main.rs");
    assert_group_files(&app, CommitGroup::Changes, &[&main]);
    assert_eq!(
        metadata(&root)
            .get("paths")
            .unwrap()
            .as_object()
            .unwrap()
            .len(),
        1
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn ignore_directory_from_tree() {
    use crate::app::input::context_menu::MenuCommand::{GitIgnoreDirectory, GitIgnored};
    use winc_editor::git::IgnoreFile;

    let Some((mut app, root)) = git_app("git-ignore-directory") else {
        return;
    };
    let src = root.join("src");
    let empty = root.join("empty");
    std::fs::create_dir(&empty).unwrap();
    app.editor.workspace.as_mut().unwrap().refresh();
    let open = |app: &mut App, path: &Path| {
        app.open_context_menu(MenuTarget::Tree(Some(path.to_path_buf())), (0.0, 0.0));
        menu_commands(app)
    };
    let ignore = GitIgnoreDirectory(IgnoreFile::Gitignore);
    let exclude = GitIgnoreDirectory(IgnoreFile::Exclude);
    assert!(!open(&mut app, &root).contains(&(ignore, true)));
    assert!(!open(&mut app, &root.join(".git")).contains(&(ignore, true)));
    assert!(open(&mut app, &empty).contains(&(exclude, true)));
    app.run_menu_command(exclude);
    let rules = std::fs::read_to_string(root.join(".git/info/exclude")).unwrap();
    assert!(rules.ends_with("/empty/\n"));
    std::fs::write(empty.join("new"), "").unwrap();
    app.git_refresh();
    assert!(open(&mut app, &empty).contains(&(GitIgnored, false)));

    // 混合目录：取消、仅写规则、停止跟踪。三种选择都保留磁盘上的文件。
    let rule_file = root.join(".gitignore");
    let tracked = || git_text(&root, &["ls-files", "--", "src"]);
    let original = tracked();
    for button in [2, 0, 1] {
        assert!(open(&mut app, &src).contains(&(ignore, true)));
        app.run_menu_command(ignore);
        paint(&mut app);
        let alert = app.overlays.alert.as_ref().unwrap();
        assert!(alert.message.contains("/src/"));
        let rect = alert.parts.buttons[button];
        app.on_mouse_move(rect.x + 4.0, rect.y + 4.0);
        app.alert_mouse_down();
        if button == 2 {
            assert!(!rule_file.exists());
        } else {
            assert_eq!(std::fs::read_to_string(&rule_file).unwrap(), "/src/\n");
        }
        if button == 1 {
            assert!(tracked().is_empty());
        } else {
            assert_eq!(tracked(), original);
        }
        assert!(src.join("main.rs").exists() && src.join("new.rs").exists());
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn ignore_menu_supports_multi_selection_and_tracked_files() {
    use crate::app::git::commit::IgnoreKind;
    use winc_editor::git::IgnoreFile;

    let Some((mut app, root)) = git_app("git-ignore-multi-tracked") else {
        return;
    };
    app.run_action(Action::ShowCommit);
    let main = root.join("src/main.rs");
    let new = root.join("src/new.rs");
    let extra = root.join("extra.log");
    std::fs::write(&extra, "log\n").unwrap();
    app.git_refresh();

    // 多选未跟踪文件时菜单提供加入 .gitignore，执行后一次写入多条规则。
    app.select_commit_files(vec![new.clone(), extra.clone()]);
    right_click_file(&mut app, &new);
    assert!(menu_commands(&app).contains(&(
        MenuCommand::GitIgnore(IgnoreFile::Gitignore, IgnoreKind::File),
        true
    )));
    app.run_menu_command(MenuCommand::GitIgnore(
        IgnoreFile::Gitignore,
        IgnoreKind::File,
    ));
    let ignore_file = root.join(".gitignore");
    git_wait(&mut app, |_| ignore_file.exists());
    let rules = std::fs::read_to_string(&ignore_file).unwrap();
    assert!(rules.contains("/src/new.rs"));
    assert!(rules.contains("/extra.log"));

    // 已跟踪的修改文件也可以右键加入 .gitignore，写入规则并停止追踪（保留本地磁盘文件）。
    right_click_file(&mut app, &main);
    assert!(menu_commands(&app).contains(&(
        MenuCommand::GitIgnore(IgnoreFile::Gitignore, IgnoreKind::File),
        true
    )));
    app.run_menu_command(MenuCommand::GitIgnore(
        IgnoreFile::Gitignore,
        IgnoreKind::File,
    ));
    git_wait(&mut app, |app| {
        std::fs::read_to_string(&ignore_file).is_ok_and(|s| s.contains("/src/main.rs"))
            && app.git.status.as_ref().is_some_and(|s| {
                !s.entries
                    .iter()
                    .any(|e| e.path == main && !e.staged_deletion())
            })
    });
    assert!(main.exists());
    let _ = std::fs::remove_dir_all(&root);
}
