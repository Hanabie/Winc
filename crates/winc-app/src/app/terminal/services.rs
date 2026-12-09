//! 「运行配置」标签及其托管的输出终端。外层标签随终端栏移动，里面的终端按配置切换。

use super::run::RunEntry;
use super::*;

/// 标签内的点击目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServiceHit {
    /// 选中第 `usize` 条运行配置（双击时直接运行或重跑）。
    Select(usize),
    /// 打开或创建运行配置文件（`.winc/run.json`）。
    Edit,
    /// 启动或重新运行当前选中的配置。
    Start,
    /// 停止当前选中配置对应的运行进程。
    Stop,
}

/// 跟随外层标签移动的选择、分栏和输出。
pub(crate) struct Services {
    /// 当前选中的配置键：`(所属目录, 配置名称)`。
    selected: Option<(PathBuf, String)>,
    /// 托管在右侧区域展示的各配置输出终端，不加入外层标签栏。
    pub(super) outputs: Vec<TermTab>,
    /// 左侧配置列表的宽度（逻辑像素）。
    width: f32,
    /// 左侧配置列表的垂直滚动偏移量（逻辑像素）。
    pub(crate) scroll: f32,
}

impl Default for Services {
    fn default() -> Self {
        Self {
            selected: None,
            outputs: Vec::new(),
            width: 190.0,
            scroll: 0.0,
        }
    }
}

impl Services {
    /// 从当前配置列表中解析选中的运行配置条目。
    pub(crate) fn current<'a>(&self, list: &'a [RunEntry]) -> Option<&'a RunEntry> {
        let (folder, name) = self.selected.as_ref()?;
        list.iter().find(|entry| entry.same(folder, name))
    }

    /// 记录当前选中的运行配置（`None` 时清空选择）。
    fn select(&mut self, entry: Option<&RunEntry>) {
        self.selected = entry.map(|entry| (entry.folder.clone(), entry.config.name.clone()));
    }

    /// 查找指定配置在当前标签页内托管的输出终端。
    pub(crate) fn output(&self, entry: &RunEntry) -> Option<&TermTab> {
        self.outputs.iter().find(|tab| {
            tab.run
                .as_ref()
                .is_some_and(|run| run.same(&entry.folder, &entry.config.name))
        })
    }

    /// 先结束作业，再按终端关闭流程释放输出。Windows 上停止还会清理脱离控制台的子进程。
    pub(super) fn stop_all(&self, client: &Client) {
        for tab in &self.outputs {
            client.send(&ToHelper::Stop { tab: tab.id });
        }
    }

    fn selected_output(&self) -> Option<usize> {
        let (folder, name) = self.selected.as_ref()?;
        self.outputs
            .iter()
            .position(|tab| tab.run.as_ref().is_some_and(|run| run.same(folder, name)))
    }

    /// 列表、分隔线和输出工具栏的范围。窄面板里至少留一半给输出。
    pub(crate) fn parts(&self, card: Rect) -> (Rect, Rect, Rect) {
        let top = (card.y + header_height(card)).min(card.bottom());
        let width = self.width.min((card.w * 0.5 - 1.0).max(0.0)).floor();
        let divider = Rect::new(card.x + width, top, 1.0, card.bottom() - top);
        let list = Rect::new(card.x, top, width, divider.h);
        let toolbar = Rect::new(
            divider.right(),
            top,
            (card.right() - divider.right()).max(0.0),
            HEADER.min(divider.h),
        );
        (list, divider, toolbar)
    }

    /// 输出卡片沿用终端布局：工具栏下沿就是网格上沿。
    pub(super) fn output_card(&self, card: Rect) -> Rect {
        let (_, _, toolbar) = self.parts(card);
        Rect::new(
            toolbar.x,
            toolbar.y,
            toolbar.w,
            (card.bottom() - toolbar.y).max(0.0),
        )
    }
}

impl TermTab {
    /// 有实际 PTY 的终端，用于关闭和退出确认。
    pub(super) fn terminals(&self) -> impl Iterator<Item = &TermTab> {
        let services = self.services.as_deref();
        self.panes()
            .filter(move |_| services.is_none())
            .chain(services.into_iter().flat_map(|services| &services.outputs))
    }

    /// 判断外层标签或其托管的任意内部输出终端是否包含终端 `id`。
    pub(super) fn contains_terminal(&self, id: u16) -> bool {
        self.id == id || self.terminals().any(|tab| tab.id == id)
    }

    /// 返回当前实际用于绘制和交互的输出终端（普通标签返回自身，Services 标签返回当前选中配置对应的输出终端）。
    pub(super) fn output_terminal(&self) -> Option<&TermTab> {
        match &self.services {
            Some(services) => services.outputs.get(services.selected_output()?),
            None => Some(self),
        }
    }

    pub(super) fn output_terminal_mut(&mut self) -> Option<&mut TermTab> {
        if self.services.is_none() {
            return Some(self);
        }
        let services = self.services.as_mut()?;
        let index = services.selected_output()?;
        services.outputs.get_mut(index)
    }
}

impl TerminalPanel {
    pub(crate) fn services(&self) -> Option<&Services> {
        self.active_tab()?.services.as_deref()
    }

    pub(super) fn services_mut(&mut self) -> Option<&mut Services> {
        self.tabs.get_mut(self.active)?.services.as_deref_mut()
    }

    pub(super) fn services_owner(&self, id: u16) -> Option<&TermTab> {
        self.all_tabs()
            .find(|tab| tab.id == id && tab.services.is_some())
    }
}

impl App {
    /// 从 shell 菜单打开；已存在时直接切到原来的栏或编辑器窗格。
    pub(in crate::app) fn open_run_services(&mut self) {
        if !self.terminal_enabled() {
            return;
        }
        let existing = (self.terminal.all_tabs())
            .find(|tab| tab.services.is_some())
            .map(|tab| tab.id);
        let t = &self.terminal;
        if let Some(at) = existing.and_then(|id| t.group_of(id)) {
            if let Some(document) = t.editor_at(at) {
                self.focus_editor_terminal_document(document);
                self.reload_run_configs();
                return;
            }
            self.reveal_services_group(at);
            if let Some(index) = self
                .terminal
                .tabs
                .iter()
                .position(|tab| Some(tab.id) == existing)
            {
                self.activate_terminal_tab(index);
            }
        } else {
            let dock = self.terminal_action_dock();
            let at = self.ensure_terminal_dock_group(dock);
            self.reveal_services_group(at);
            self.blur_terminal_tab();
            let t = &mut self.terminal;
            t.next_id = t.next_id.wrapping_add(1);
            let mut services = Services::default();
            services.select(
                self.run
                    .list
                    .iter()
                    .find(|entry| !winc_backend::is_remote(&entry.folder)),
            );
            let mut tab = TermTab::new(
                t.next_id,
                Size {
                    cols: 1,
                    rows: 1,
                    width: 0,
                    height: 0,
                },
            );
            tab.services = Some(Box::new(services));
            t.place_tab(at, tab, None);
            self.terminal_activated();
        }
        self.reload_run_configs();
        self.relayout();
        self.request_redraw();
    }

    fn reveal_services_group(&mut self, at: usize) {
        let dock = self.terminal.group_dock(at);
        self.reveal_terminal_dock(dock);
        self.set_dock_open(dock, true);
        self.hide_aux_tab(dock);
        self.focus_terminal_group(at);
        self.focus = Focus::Terminal;
    }

    /// 配置文件读好后，沿用仍存在的选择；否则选第一个本地配置。
    pub(super) fn sync_services_selection(&mut self) {
        let changed = self
            .terminal
            .services()
            .is_some_and(|services| services.current(&self.run.list).is_none());
        if changed {
            self.blur_terminal_tab();
        }
        let list = &self.run.list;
        let first = list
            .iter()
            .find(|entry| !winc_backend::is_remote(&entry.folder));
        let tabs = self.terminal.tabs.iter_mut().chain(
            self.terminal
                .groups
                .iter_mut()
                .flat_map(|group| &mut group.tabs),
        );
        for services in tabs.filter_map(|tab| tab.services.as_deref_mut()) {
            if services.current(list).is_none() {
                services.select(first);
            }
        }
        if changed {
            self.terminal_activated();
        }
    }

    /// 处理「运行配置」标签内的点击或双击事件：切换选中项、双击直接运行、编辑配置或启停服务。
    pub(in crate::app) fn press_service(&mut self, hit: ServiceHit, double: bool) {
        let Some(tab) = self
            .terminal
            .active_tab()
            .filter(|tab| tab.services.is_some())
        else {
            return;
        };
        let owner = tab.id;
        match hit {
            ServiceHit::Select(index) => {
                let Some(entry) = self.run.list.get(index).cloned() else {
                    return;
                };
                self.blur_terminal_tab();
                if let Some(services) = self.terminal.services_mut() {
                    services.select(Some(&entry));
                }
                self.focus = Focus::Terminal;
                self.terminal_activated();
                self.relayout();
                if double {
                    self.request_service_run(owner, entry);
                }
            }
            ServiceHit::Edit => {
                let folder = self.service_entry().map(|entry| entry.folder.clone());
                self.edit_run_configs_in(folder);
            }
            ServiceHit::Start => {
                if let Some(entry) = self.service_entry().cloned() {
                    self.request_service_run(owner, entry);
                }
            }
            ServiceHit::Stop => self.stop_service(owner),
        }
        self.request_redraw();
    }

    /// 返回当前激活的「运行配置」标签中选中的配置条目。
    pub(crate) fn service_entry(&self) -> Option<&RunEntry> {
        self.terminal.services()?.current(&self.run.list)
    }

    /// 判断指定运行配置在托管输出终端中是否仍在运行。
    pub(crate) fn service_running(&self, entry: &RunEntry) -> bool {
        !self.terminal.crashed
            && self
                .terminal
                .all_tabs()
                .find_map(|tab| tab.services.as_ref())
                .and_then(|services| services.output(entry))
                .is_some_and(|tab| tab.ended.is_none())
    }

    /// 返回左侧列表展示的标签名；多目录存在同名配置时附加所属目录名区分。
    pub(crate) fn service_label(&self, entry: &RunEntry) -> String {
        let name = &entry.config.name;
        if self
            .run
            .list
            .iter()
            .any(|other| other.config.name == *name && other.folder != entry.folder)
        {
            format!("{name} · {}", winc_editor::display_name(&entry.folder))
        } else {
            name.clone()
        }
    }

    pub(in crate::app) fn service_list_at(&self, x: f32, y: f32) -> bool {
        self.terminal_shown_at(x, y)
            && self
                .terminal
                .services()
                .is_some_and(|services| services.parts(self.terminal_whole_card()).0.contains(x, y))
    }

    pub(in crate::app) fn scroll_services(&mut self, dy: f32) {
        let count = self
            .run
            .list
            .iter()
            .filter(|entry| !winc_backend::is_remote(&entry.folder))
            .count();
        let card = self.terminal_whole_card();
        if let Some(services) = self.terminal.services_mut() {
            let height = services.parts(card).0.h;
            let limit = ((count + 1) as f32 * crate::theme::TREE_ROW - height).max(0.0);
            services.scroll = (services.scroll - dy).clamp(0.0, limit);
        }
    }

    /// 拖拽分隔线调整左侧配置列表宽度（`None` 时重置为默认宽度）。
    pub(super) fn resize_services_list(&mut self, x: Option<f32>) {
        let card = self.terminal_whole_card();
        if let Some(services) = self.terminal.services_mut() {
            services.width = x.map_or(Services::default().width, |x| {
                (x - card.x).clamp(72.0, (card.w * 0.5).max(72.0))
            });
        }
        self.relayout();
        self.request_redraw();
    }

    /// 在配置文件再次读好后按点击时的目录和名字运行，避免切换选择时误启动其他配置。
    fn request_service_run(&mut self, owner: u16, entry: RunEntry) {
        if winc_backend::is_remote(&entry.folder) || self.remote_has_no_run_configs() {
            return;
        }
        self.reload_run_configs_then(move |app| {
            if app.terminal.services_owner(owner).is_none() {
                return;
            }
            if let Some(entry) = app
                .run
                .list
                .iter()
                .find(|run| run.same(&entry.folder, &entry.config.name))
                .cloned()
            {
                app.confirm_run(entry, Some(owner));
            }
        });
    }

    fn stop_service(&mut self, owner: u16) {
        let Some(entry) = self.service_entry().cloned() else {
            return;
        };
        let t = &mut self.terminal;
        t.run_queue.retain(|start| {
            start.owner != Some(owner) || !start.entry.same(&entry.folder, &entry.config.name)
        });
        let Some(tab) = t.tab_mut().filter(|tab| tab.ended.is_none()) else {
            return;
        };
        tab.rerun = false;
        tab.stopped = true;
        let id = tab.id;
        if let Some(client) = &t.client {
            client.send(&ToHelper::Stop { tab: id });
        }
    }

    /// 在指定「运行配置」标签中启动或重新运行 `entry`；若正在运行则先停止再自动重启。
    pub(super) fn start_service(&mut self, owner: u16, entry: RunEntry) {
        if self.terminal.services_owner(owner).is_none() {
            return;
        }
        if self.terminal.crashed {
            self.restart_terminal_after_crash();
        }
        let old = self
            .terminal
            .services_owner(owner)
            .and_then(|tab| tab.services.as_ref())
            .and_then(|services| services.output(&entry))
            .map(|tab| (tab.id, tab.ended.is_none()));
        if let Some((id, true)) = old
            && let Some(at) = self.terminal.group_of(owner)
        {
            self.with_terminal_group(at, |app| {
                let t = &mut app.terminal;
                let Some(tab) = t.by_id(id) else { return };
                tab.run = Some(entry);
                let stopping = std::mem::replace(&mut tab.rerun, true) || tab.stopped;
                if !stopping && let Some(client) = &t.client {
                    client.send(&ToHelper::Stop { tab: id });
                }
            });
            return;
        }
        self.terminal.run_queue.retain(|start| {
            start.owner != Some(owner) || !start.entry.same(&entry.folder, &entry.config.name)
        });
        self.queue_run(entry, Some(owner), old.map(|(id, _)| id));
        self.start_terminal();
        self.relayout();
        self.request_redraw();
    }
}
