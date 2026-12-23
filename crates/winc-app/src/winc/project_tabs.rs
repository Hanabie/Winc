//! 项目标签的排序、迁移和关闭。后台事件始终按项目编号投递，项目换窗口时编号不变。

use std::ops::{Deref, DerefMut};

use super::*;

/// 窗口容器与项目实例之间调度项目标签页的请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectRequest {
    /// 在指定窗口添加项目。
    Open(WindowKey, PathBuf),
    /// 选中项目。
    Select(WindowKey),
    /// 关闭项目。
    Close(WindowKey),
    /// 保留指定项目，关闭同窗口中的其他项目。
    CloseOthers(WindowKey),
    /// 依次检查并关闭该窗口。
    CloseWindow(WindowKey),
    /// 将项目移到新窗口。
    Detach(WindowKey),
    /// 将其他窗口的项目移入指定项目所在的窗口。
    Merge(WindowKey),
    /// 把源项目移到目标项目原来的位置。
    Reorder(WindowKey, WindowKey),
    /// 恢复项目标签组；指定项目时复用它所在的窗口。
    Restore(winc_config::ProjectWindow, Option<WindowKey>),
}

/// 正在依次执行关闭或退出检查的多项目队列状态。
pub(super) struct ClosingProjects {
    original: WindowKey,
    current: Option<WindowKey>,
    rest: Vec<WindowKey>,
    approved: Vec<WindowKey>,
    window: bool,
}

impl Deref for Slot {
    type Target = Project;

    fn deref(&self) -> &Project {
        &self.foreground
    }
}

impl DerefMut for Slot {
    fn deref_mut(&mut self) -> &mut Project {
        &mut self.foreground
    }
}

impl Slot {
    /// 创建一个初始只包含单个前台项目的窗口槽位。
    pub(super) fn new(foreground: Project) -> Self {
        Self {
            foreground,
            background: Vec::new(),
            active_index: 0,
            closing: None,
            active_at: 0,
        }
    }

    /// 按顶部项目标签从左到右的顺序迭代窗口内的全部项目。
    pub(super) fn projects(&self) -> impl Iterator<Item = &Project> {
        let (left, right) = self.background.split_at(self.active_index);
        left.iter().chain([&self.foreground]).chain(right)
    }

    /// 按顶部项目标签从左到右的顺序可变迭代窗口内的全部项目。
    pub(super) fn projects_mut(&mut self) -> impl Iterator<Item = &mut Project> {
        let (left, right) = self.background.split_at_mut(self.active_index);
        left.iter_mut().chain([&mut self.foreground]).chain(right)
    }

    /// 判断当前窗口槽位是否包含编号为 `key` 的项目。
    pub(super) fn contains(&self, key: WindowKey) -> bool {
        self.projects().any(|project| project.key == key)
    }

    /// 将同一窗口内的后台项目 `key` 切换为前台并接管系统窗口资源。
    pub(super) fn select(&mut self, key: WindowKey) {
        if self.key == key {
            return;
        }
        let Some(index) = self.background.iter().position(|p| p.key == key) else {
            return;
        };
        let mut next = self.background.remove(index);
        self.foreground.app.transfer_window(&mut next.app);
        // 取出的标签如果在旧前台左侧，旧前台在剩余列表中的插入位置随之前移一格。
        let former_index = self.active_index - usize::from(index < self.active_index);
        let next_index = index + usize::from(index >= self.active_index);
        let former = std::mem::replace(&mut self.foreground, next);
        self.background.insert(former_index, former);
        self.active_index = next_index;
        self.refresh_tabs();
    }

    fn refresh_tabs(&mut self) {
        let tabs = if self.background.is_empty() {
            Vec::new()
        } else {
            self.projects()
                .map(|p| (p.key, p.app.project_tab_name()))
                .collect()
        };
        self.foreground.app.set_project_tabs(tabs);
    }

    fn take(&mut self, key: WindowKey) -> Option<Project> {
        if self.key == key {
            let next = self
                .background
                .get(self.active_index)
                .or_else(|| self.background.last())?
                .key;
            self.select(next);
        }
        let index = self.background.iter().position(|p| p.key == key)?;
        let project = self.background.remove(index);
        self.active_index -= usize::from(index < self.active_index);
        self.refresh_tabs();
        Some(project)
    }

    fn reorder(&mut self, key: WindowKey, target: WindowKey) {
        if key == target {
            return;
        }
        let Some(to) = self.projects().position(|p| p.key == target) else {
            return;
        };
        if key == self.key {
            self.active_index = to;
        } else if let Some(project) = self.take(key) {
            let index = to.min(self.background.len());
            let index = if to > self.active_index {
                to - 1
            } else {
                index
            };
            self.background.insert(index, project);
            self.active_index += usize::from(to <= self.active_index);
        }
        self.refresh_tabs();
    }
}

impl Winc {
    pub(super) fn projects(&self) -> impl Iterator<Item = &Project> {
        self.windows.iter().flat_map(Slot::projects)
    }

    pub(super) fn projects_mut(&mut self) -> impl Iterator<Item = &mut Project> {
        self.windows.iter_mut().flat_map(Slot::projects_mut)
    }

    pub(super) fn connect_project(&self, key: WindowKey, app: &mut App) {
        app.link.key = Some(key);
        app.link.shared = Rc::clone(&self.shared);
        app.ask_on_quit = Arc::clone(&self.shared.ask_on_quit);
        app.clipboard
            .share_writes(Arc::clone(&self.shared.clipboard_writes));
    }

    pub(super) fn project_with(&self, path: &Path) -> Option<WindowKey> {
        let same = |open: &Path| winc_editor::same_folder(open, path);
        self.projects()
            .find(|p| p.app.session_key().as_deref().is_some_and(same))
            .or_else(|| {
                self.projects()
                    .find(|p| p.app.editor.root().is_some_and(same))
            })
            .map(|p| p.key)
    }

    fn slot_index(&self, key: WindowKey) -> Option<usize> {
        self.windows.iter().position(|slot| slot.contains(key))
    }

    fn open_project_tab(&mut self, source: WindowKey, path: &Path) -> Option<WindowKey> {
        if let Some(key) = self.project_with(path) {
            self.focus_project(key);
            return Some(key);
        }
        let index = self.slot_index(source)?;
        let template = self.template.clone()?;
        let app = &self.windows[index].app;
        let from = Some((app.config.clone(), None, Some(app.fonts())));
        let (key, mut app) = self.build_project(template, from)?;
        self.connect_project(key, &mut app);
        app.open_folder_now(path);
        app.editor.workspace.as_ref()?;
        let config_rev = app.store.config_rev;
        self.windows[index].background.push(Project {
            key,
            app,
            config_rev,
        });
        self.focus_project(key);
        self.refresh_shared();
        Some(key)
    }

    pub(super) fn focus_project(&mut self, key: WindowKey) {
        self.activate(key);
        if let Some(app) = self.by_key(key) {
            app.raise();
        }
    }

    pub(super) fn project_request(
        &mut self,
        loop_: Option<&ActiveEventLoop>,
        request: ProjectRequest,
    ) {
        match request {
            ProjectRequest::Open(source, path) => {
                self.open_project_tab(source, &path);
            }
            ProjectRequest::Select(key) => self.focus_project(key),
            ProjectRequest::Close(key) => self.start_project_close(key, false, false),
            ProjectRequest::CloseOthers(key) => self.start_project_close(key, true, false),
            ProjectRequest::CloseWindow(key) => self.start_project_close(key, false, true),
            ProjectRequest::Detach(key) => self.detach_project(loop_, key),
            ProjectRequest::Merge(key) => self.merge_projects(key),
            ProjectRequest::Reorder(key, target) => {
                if let Some(index) = self.slot_index(key) {
                    self.windows[index].reorder(key, target);
                }
            }
            ProjectRequest::Restore(group, first) => {
                self.restore_project_group(loop_, group, first)
            }
        }
    }

    fn detach_project(&mut self, loop_: Option<&ActiveEventLoop>, key: WindowKey) {
        let Some(index) = self.slot_index(key) else {
            return;
        };
        if self.windows[index].closing.is_some() || self.quitting.is_some() {
            return;
        }
        let cascade = self.windows[index].app.cascade_from();
        let Some(mut project) = self.windows[index].take(key) else {
            return;
        };
        project.app.opening.cascade = cascade;
        project.app.opening.project_detached = true;
        project.app.set_project_tabs(Vec::new());
        if let Some(loop_) = loop_ {
            project.app.resumed(loop_);
        }
        if loop_.is_some() && project.app.system_window().is_none() {
            project.app.opening.project_detached = false;
            project.app.window.hidden = false;
            self.windows[index].background.push(project);
            self.focus_project(key);
            return;
        }
        self.windows.push(Slot::new(project));
        self.focus_project(key);
    }

    fn merge_projects(&mut self, key: WindowKey) {
        if self.quitting.is_some() || self.windows.iter().any(|s| s.closing.is_some()) {
            return;
        }
        let Some(index) = self.slot_index(key) else {
            return;
        };
        let mut target = self.windows.remove(index);
        let mut keep = Vec::new();
        for mut slot in self.windows.drain(..) {
            if slot.app.window.hidden
                || (slot.background.is_empty() && slot.app.editor.root().is_none())
            {
                keep.push(slot);
                continue;
            }
            slot.foreground.app.release_project_window();
            slot.background.insert(slot.active_index, slot.foreground);
            target.background.extend(slot.background);
        }
        target.refresh_tabs();
        keep.insert(index.min(keep.len()), target);
        self.windows = keep;
        self.focus_project(key);
    }

    fn start_project_close(&mut self, key: WindowKey, others: bool, window: bool) {
        let Some(index) = self.slot_index(key) else {
            return;
        };
        let slot = &mut self.windows[index];
        if slot.closing.is_some() || self.quitting.is_some() {
            return;
        }
        let rest = slot
            .projects()
            .filter(|p| window || (p.key != key) == others)
            .map(|p| p.key)
            .collect();
        slot.closing = Some(ClosingProjects {
            original: slot.key,
            current: None,
            rest,
            approved: Vec::new(),
            window,
        });
    }

    pub(super) fn advance_project_closes(&mut self) {
        let mut focus = None;
        for slot in &mut self.windows {
            let Some(mut close) = slot.closing.take() else {
                continue;
            };
            loop {
                if let Some(key) = close.current {
                    let Some(project) = slot.projects_mut().find(|p| p.key == key) else {
                        break;
                    };
                    if project.app.take_project_close_approval() {
                        close.approved.push(key);
                        close.current = None;
                    } else if project.app.closing_pending() {
                        slot.closing = Some(close);
                        break;
                    } else {
                        slot.select(close.original);
                        focus = Some(slot.key);
                        break;
                    }
                }
                if let Some(key) = close.rest.pop() {
                    slot.select(key);
                    focus = Some(key);
                    slot.app.request_project_close(close.window);
                    close.current = Some(key);
                    continue;
                }
                slot.select(close.original);
                focus = Some(slot.key);
                if close.window {
                    for key in close
                        .approved
                        .into_iter()
                        .filter(|key| *key != close.original)
                    {
                        if let Some(mut project) = slot.take(key) {
                            project.app.finish_project_close(true);
                        }
                    }
                    slot.app.finish_group_close();
                } else {
                    for key in close.approved {
                        if let Some(mut project) = slot.take(key) {
                            project.app.finish_project_close(false);
                        }
                    }
                    if close.original != slot.key {
                        focus = Some(slot.key);
                    }
                }
                break;
            }
        }
        if let Some(key) = focus {
            self.activate(key);
        }
    }

    pub(super) fn saved_project_groups(&self, reopen: bool) -> Vec<winc_config::ProjectWindow> {
        if self.windows.iter().all(|slot| slot.background.is_empty()) {
            return Vec::new();
        }
        let active = self.active_key();
        let mut groups: Vec<_> = self
            .windows
            .iter()
            .filter(|slot| reopen && !slot.app.window.hidden)
            .filter_map(|slot| {
                let current = slot.app.session_key()?;
                let projects: Vec<_> = slot
                    .projects()
                    .filter_map(|p| p.app.session_key())
                    .collect();
                let selected = projects.iter().position(|p| *p == current)?;
                Some((
                    Some(slot.key) == active,
                    winc_config::ProjectWindow {
                        projects,
                        active: selected,
                    },
                ))
            })
            .collect();
        groups.sort_by_key(|(current, _)| *current);
        groups.into_iter().map(|(_, group)| group).collect()
    }

    /// 将上次的项目标签组加入启动后的窗口请求。
    pub(crate) fn restore_project_windows(&mut self, mut groups: Vec<winc_config::ProjectWindow>) {
        let Some(last) = groups.pop() else { return };
        let startup = self.active_key();
        let first = startup.filter(|key| {
            self.projects()
                .find(|p| p.key == *key)
                .and_then(|p| p.app.session_key())
                .as_ref()
                == last.projects.get(last.active)
        });
        for group in groups {
            self.shared
                .request(Request::Project(ProjectRequest::Restore(group, None)));
        }
        self.shared
            .request(Request::Project(ProjectRequest::Restore(last, first)));
        if let Some(startup) = startup {
            self.shared.request(Request::Focus(startup, None));
        }
    }

    fn restore_project_group(
        &mut self,
        loop_: Option<&ActiveEventLoop>,
        group: winc_config::ProjectWindow,
        first: Option<WindowKey>,
    ) {
        let available = |path: &&PathBuf| {
            winc_backend::is_remote(path)
                || winc_backend::fs::is_dir(path)
                || (crate::app::workspace::project::is_project(path)
                    && winc_backend::fs::is_file(path))
        };
        let active = group
            .projects
            .get(group.active)
            .filter(available)
            .or_else(|| group.projects.iter().find(available));
        let Some(active) = active else { return };
        let Some(key) =
            first.or_else(|| self.new_window(loop_?, Some(active.clone()), None, false))
        else {
            return;
        };
        let Some(index) = self.slot_index(key) else {
            return;
        };
        let mut order = Vec::new();
        for path in &group.projects {
            let found = if path == active {
                Some(key)
            } else {
                self.open_project_tab(key, path)
            };
            if let Some(found) = found {
                order.push(found);
            }
        }
        for (to, project) in order.into_iter().enumerate() {
            let slot = &mut self.windows[index];
            let before = slot.projects().nth(to).map(|p| p.key);
            if let Some(before) = before {
                slot.reorder(project, before);
            }
        }
        self.focus_project(key);
    }
}
