//! 勾选式提交视图的更改列表：按仓库保存，文件归属以相对仓库根目录的路径写入磁盘。

use std::io::{self, ErrorKind};

use winc_config::Json;

use super::*;
use crate::app::NoticeKind;
use crate::app::git::form::FormKind;
use crate::app::input::context_menu::MenuEntry;
use crate::layout::DialogPart;

/// 默认更改列表的固定编号，始终存在且不可删除。
const DEFAULT_ID: u32 = 0;
/// 默认更改列表持久化时的名称。
const DEFAULT_NAME: &str = "Changes";
/// 更改列表状态在各 Git 仓库下的持久化路径。
const FILE: &str = ".winc/changelists.json";

/// 单个更改列表的定义。
#[derive(Clone, Debug, PartialEq, Eq)]
struct Changelist {
    /// 列表唯一编号（`0` 保留给默认更改列表）。
    id: u32,
    /// 显示名称。
    name: String,
    /// 可选备注，提交信息为空时可自动带入。
    comment: String,
}

impl Changelist {
    /// 返回界面展示用的标题：未重命名的默认列表随当前语言显示本地化名称。
    fn title(&self) -> &str {
        if self.id == DEFAULT_ID && self.name == DEFAULT_NAME {
            CommitGroup::Changes.title()
        } else {
            &self.name
        }
    }
}

/// 单个仓库在勾选式提交视图下的全部更改列表状态与文件归属映射。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Changelists {
    /// 有序更改列表，第一项通常为默认列表。
    lists: Vec<Changelist>,
    /// 当前激活的更改列表编号：新出现的已跟踪改动自动归入该列表。
    active_id: u32,
    /// 绝对路径到所属更改列表编号的映射（磁盘上以相对仓库根目录路径存储）。
    paths: HashMap<PathBuf, u32>,
}

impl Default for Changelists {
    fn default() -> Self {
        Self {
            lists: vec![Changelist {
                id: DEFAULT_ID,
                name: DEFAULT_NAME.to_owned(),
                comment: String::new(),
            }],
            active_id: DEFAULT_ID,
            paths: HashMap::new(),
        }
    }
}

impl Changelists {
    fn get(&self, id: u32) -> Option<&Changelist> {
        self.lists.iter().find(|list| list.id == id)
    }

    fn read(root: &Path) -> io::Result<Option<Self>> {
        let text = match winc_backend::fs::read_to_string(root.join(FILE)) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        Self::from_json(root, &text)
            .map(Some)
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidData, t!("git-changelist-invalid")))
    }

    fn from_json(root: &Path, text: &str) -> Option<Self> {
        let json = Json::parse(text)?;
        let id = |value: &Json| value.as_str()?.parse::<u32>().ok();
        let mut lists = Vec::new();
        let mut ids = HashSet::new();
        for value in json.get("changelists")?.as_array()? {
            let id = id(value.get("id")?)?;
            let name = value.get("name")?.as_str()?.to_owned();
            let comment = value
                .get("comment")
                .and_then(Json::as_str)
                .unwrap_or("")
                .to_owned();
            if !ids.insert(id) || value.get("is_default")?.as_bool()? != (id == DEFAULT_ID) {
                return None;
            }
            lists.push(Changelist { id, name, comment });
        }
        if !ids.contains(&DEFAULT_ID) {
            return None;
        }
        let active = id(json.get("active_id")?)?;
        let active_id = if ids.contains(&active) {
            active
        } else {
            DEFAULT_ID
        };
        let paths = json
            .get("paths")?
            .as_object()?
            .iter()
            .filter_map(|(path, value)| {
                let relative = Path::new(path);
                let id = id(value)?;
                if !ids.contains(&id)
                    || relative.as_os_str().is_empty()
                    || !relative
                        .components()
                        .all(|c| matches!(c, std::path::Component::Normal(_)))
                {
                    return None;
                }
                Some((root.join(relative), id))
            })
            .collect();
        Some(Self {
            lists,
            active_id,
            paths,
        })
    }

    fn write(&self, root: &Path) -> Result<(), String> {
        let id_value = |id: u32| Json::String(id.to_string());
        let lists = self
            .lists
            .iter()
            .map(|list| {
                Json::object([
                    ("id", id_value(list.id)),
                    ("name", Json::String(list.name.clone())),
                    (
                        "comment",
                        if list.comment.is_empty() {
                            Json::Null
                        } else {
                            Json::String(list.comment.clone())
                        },
                    ),
                    ("is_default", Json::Bool(list.id == DEFAULT_ID)),
                ])
            })
            .collect();
        let paths = self.paths.iter().filter_map(|(path, &id)| {
            let relative = path.strip_prefix(root).ok()?.to_str()?;
            Some((relative, id_value(id)))
        });
        let text = Json::object([
            ("changelists", Json::Array(lists)),
            ("active_id", id_value(self.active_id)),
            ("paths", Json::object(paths)),
        ])
        .compact();
        winc_backend::fs::save(root.join(FILE), &Default::default(), |out| {
            out.write_all(text.as_bytes())?;
            out.write_all(b"\n")
        })
        .map(drop)
        .map_err(|error| error.to_string())
    }

    /// 状态列表可能截断；没有读到的路径在读到完整状态前保留。冲突文件失去原归属。
    fn classify(&mut self, root: &Path, status: &Status) -> bool {
        let mut changed = false;
        if !status.truncated {
            let present: HashSet<&Path> = status.entries.iter().map(|e| e.path.as_path()).collect();
            let before = self.paths.len();
            self.paths
                .retain(|path, _| present.contains(path.as_path()));
            changed |= before != self.paths.len();
        }
        for entry in &status.entries {
            if entry.conflicted() {
                changed |= self.paths.remove(&entry.path).is_some();
            } else if !entry.untracked()
                && entry.path.starts_with(root)
                && let std::collections::hash_map::Entry::Vacant(slot) =
                    self.paths.entry(entry.path.clone())
            {
                slot.insert(self.active_id);
                changed = true;
            }
        }
        changed
    }

    fn remove(&mut self, id: u32) {
        self.lists.retain(|list| list.id != id);
        if self.active_id == id {
            self.active_id = DEFAULT_ID;
        }
    }

    /// 只清理由这次提交变空的列表，刚新建的空列表继续保留。
    fn committed(&mut self, paths: &[PathBuf]) -> bool {
        let affected: HashSet<u32> = paths.iter().filter_map(|p| self.paths.remove(p)).collect();
        if affected.is_empty() {
            return false;
        }
        let occupied: HashSet<u32> = self.paths.values().copied().collect();
        for id in affected
            .difference(&occupied)
            .copied()
            .filter(|&id| id != DEFAULT_ID)
        {
            self.remove(id);
        }
        true
    }
}

impl CommitGroup {
    /// 根据更改列表编号构造对应的分组标识。
    fn for_list(id: u32) -> Self {
        if id == DEFAULT_ID {
            Self::Changes
        } else {
            Self::Changelist(id)
        }
    }

    /// 若当前分组对应某个更改列表，返回其编号；冲突与未跟踪分组返回 `None`。
    pub(in crate::app) fn changelist_id(self) -> Option<u32> {
        match self {
            Self::Changes => Some(DEFAULT_ID),
            Self::Changelist(id) => Some(id),
            _ => None,
        }
    }
}

impl CommitState {
    /// 返回当前视图模式下按自上而下顺序排列的全部分组。
    pub(super) fn groups(&self) -> Vec<CommitGroup> {
        match &self.changelists {
            Some(data) if !self.staging => std::iter::once(CommitGroup::Conflicts)
                .chain(data.lists.iter().map(|list| CommitGroup::for_list(list.id)))
                .chain([CommitGroup::Untracked])
                .collect(),
            _ => CommitGroup::ALL.to_vec(),
        }
    }

    /// 判断文件 `entry` 在勾选式模式下归属的分组：冲突置顶，未跟踪默认留在未跟踪组，其余按映射或 Active 归类。
    pub(super) fn changelist_group(&self, entry: &Entry) -> CommitGroup {
        if entry.conflicted() {
            return CommitGroup::Conflicts;
        }
        let data = self.changelists.as_ref();
        if let Some(&id) = data.and_then(|data| data.paths.get(&entry.path)) {
            CommitGroup::for_list(id)
        } else if entry.untracked() {
            CommitGroup::Untracked
        } else {
            CommitGroup::for_list(data.map_or(DEFAULT_ID, |data| data.active_id))
        }
    }

    pub(in crate::app) fn group_holds(&self, group: CommitGroup, entry: &Entry) -> bool {
        if self.staging {
            group.holds(entry, true)
        } else {
            self.changelist_group(entry) == group
        }
    }

    pub(crate) fn changelist_active(&self, group: CommitGroup) -> bool {
        !self.staging
            && group.changelist_id().is_some_and(|id| {
                id == self
                    .changelists
                    .as_ref()
                    .map_or(DEFAULT_ID, |data| data.active_id)
            })
    }

    pub(crate) fn changelist_title(&self, group: CommitGroup) -> &str {
        if !self.staging
            && let Some(list) = group
                .changelist_id()
                .and_then(|id| self.changelists.as_ref()?.get(id))
        {
            return list.title();
        }
        group.title()
    }
}

impl App {
    /// 接收新状态后归类；暂存区视图不读写更改列表。
    pub(in crate::app::git) fn sync_changelists(&mut self) {
        if self.git.commit.staging() || self.git.commit.busy {
            return;
        }
        let (Some(root), Some(status)) = (&self.git.root, &self.git.status) else {
            return;
        };
        let commit = &mut self.git.commit;
        commit.picks.retain(status);
        // 每次刷新读最近一次写入，避免另一窗口的归属更新被这边旧的状态覆盖。
        let pending = commit.changelist_needs_save;
        let loaded = if pending {
            commit.changelists.clone()
        } else {
            match Changelists::read(root) {
                Ok(data) => data,
                Err(error) => {
                    if !commit.changelist_read_failed {
                        commit.changelist_read_failed = true;
                        self.changelist_error(error);
                    }
                    return;
                }
            }
        };
        commit.changelist_read_failed = false;
        let missing = loaded.is_none();
        let mut data = loaded.unwrap_or_default();
        let changed = data.classify(root, status);
        let result = if changed || missing || pending {
            data.write(root)
        } else {
            Ok(())
        };
        if commit.changelists.as_ref() != Some(&data) {
            commit.picks.touch();
            commit.layout += 1;
            commit.overflow = None;
        }
        commit.changelists = Some(data);
        commit.changelist_needs_save = result.is_err();
        if let Err(error) = result
            && !pending
        {
            self.changelist_error(error);
        }
    }

    fn changelist_error(&mut self, error: impl std::fmt::Display) {
        self.notify(
            NoticeKind::Error,
            t!("git-changelist-storage-error", error = error.to_string()),
        );
    }

    /// 手动操作先写入磁盘，失败时保留界面上的原状态。
    fn update_changelists(&mut self, data: Changelists) -> bool {
        let Some(root) = &self.git.root else {
            return false;
        };
        if let Err(error) = data.write(root) {
            self.changelist_error(error);
            return false;
        }
        self.set_changelists(data);
        true
    }

    fn set_changelists(&mut self, data: Changelists) {
        let commit = &mut self.git.commit;
        let valid = |group: &CommitGroup| {
            group
                .changelist_id()
                .is_none_or(|id| data.get(id).is_some())
        };
        commit.collapsed.retain(valid);
        commit.collapsed_dirs.retain(|group, _| valid(group));
        commit.changelists = Some(data);
        commit.changelist_needs_save = false;
        commit.picks.touch();
        commit.layout += 1;
        commit.motion = None;
        commit.fold_motion = None;
        commit.shift = None;
        commit.overflow = None;
        self.git.generation += 1;
        self.request_redraw();
    }

    /// 勾选的文件涉及多个列表时，优先取 Active 的备注，其次按分组顺序取第一条备注。
    pub(in crate::app::git) fn fill_changelist_comment(&mut self) {
        let commit = &mut self.git.commit;
        if commit.staging
            || commit.amend
            || commit.busy
            || self
                .git
                .status
                .as_ref()
                .is_some_and(|s| s.operation.is_some())
        {
            return;
        }
        let (Some(status), Some(data)) = (&self.git.status, &commit.changelists) else {
            return;
        };
        let checked: HashSet<u32> = commit
            .picked_entries(status)
            .filter_map(|e| commit.changelist_group(e).changelist_id())
            .collect();
        let comment = data
            .get(data.active_id)
            .into_iter()
            .chain(&data.lists)
            .find(|list| checked.contains(&list.id) && !list.comment.is_empty())
            .map(|list| (list.id, list.comment.clone()));
        if comment != commit.changelist_comment
            && commit.message.text().trim().is_empty()
            && let Some((_, text)) = &comment
        {
            commit.message.set_text(text);
            commit.message.set_caret(text.len(), false);
        }
        commit.changelist_comment = comment;
    }

    /// 只有勾选式的更改列表标题能打开列表菜单。
    pub(in crate::app) fn changelist_context_group(&self, group: CommitGroup) -> Option<u32> {
        if self.git.commit.staging() {
            return None;
        }
        group.changelist_id()
    }

    /// 构造指定更改列表分组标题行的右键菜单（新建、设为 Active、编辑、删除、整组回滚）。
    pub(in crate::app) fn changelist_group_menu(&self, id: u32) -> Vec<MenuEntry> {
        let commit = &self.git.commit;
        let data = commit.changelists.as_ref();
        let available = self.changelists_editable() && data.is_some_and(|d| d.get(id).is_some());
        let files = !self
            .commit_rows()
            .group(CommitGroup::for_list(id))
            .is_empty();
        vec![
            MenuEntry::Item(MenuCommand::ChangelistNew, self.changelists_editable()),
            MenuEntry::Item(
                MenuCommand::ChangelistActive(id),
                available && data.is_some_and(|d| d.active_id != id),
            ),
            MenuEntry::Item(MenuCommand::ChangelistEdit(id), available),
            MenuEntry::Item(
                MenuCommand::ChangelistDelete(id),
                available && id != DEFAULT_ID,
            ),
            MenuEntry::Separator,
            MenuEntry::Item(MenuCommand::ChangelistRollback(id), available && files),
        ]
    }

    /// 未显示的空列表仍可从标题栏的「更改」子菜单管理。
    pub(super) fn hidden_changelist_menus(&self) -> Vec<MenuEntry> {
        let Some(data) = &self.git.commit.changelists else {
            return Vec::new();
        };
        let rows = self.commit_rows();
        let shown: HashSet<_> = rows.groups_shown().collect();
        data.lists
            .iter()
            .filter(|list| !shown.contains(&CommitGroup::for_list(list.id)))
            .map(|list| {
                MenuEntry::Submenu(list.title().to_owned(), self.changelist_group_menu(list.id))
            })
            .collect()
    }

    /// 当前是否允许修改更改列表（非暂存区视图、非提交忙碌中且元数据加载正常）。
    pub(in crate::app) fn changelists_editable(&self) -> bool {
        let commit = &self.git.commit;
        !commit.staging
            && !commit.busy
            && !commit.changelist_read_failed
            && commit.changelists.is_some()
    }

    pub(in crate::app) fn changelist_label(&self, id: u32) -> &str {
        self.git
            .commit
            .changelists
            .as_ref()
            .and_then(|data| data.get(id))
            .map_or("", Changelist::title)
    }

    /// 为选中的文件列表构造「移动到另一个更改列表」子菜单（含「新建更改列表…」快捷入口）。
    pub(in crate::app) fn changelist_move_menu(&self, paths: &[PathBuf]) -> Option<MenuEntry> {
        if !self.changelists_editable() {
            return None;
        }
        let data = self.git.commit.changelists.as_ref()?;
        let entries = self.git.status.as_ref()?.entries.iter();
        if !paths
            .iter()
            .all(|path| entries.clone().any(|e| e.path == *path && !e.conflicted()))
        {
            return None;
        }
        let mut items: Vec<_> = data
            .lists
            .iter()
            .filter(|list| {
                paths
                    .iter()
                    .any(|path| data.paths.get(path) != Some(&list.id))
            })
            .map(|list| MenuEntry::Item(MenuCommand::ChangelistMove(list.id), true))
            .collect();
        if !items.is_empty() {
            items.push(MenuEntry::Separator);
        }
        items.push(MenuEntry::Item(MenuCommand::ChangelistNewForFiles, true));
        Some(MenuEntry::Submenu(
            t!("git-changelist-move").to_owned(),
            items,
        ))
    }

    /// 执行更改列表相关的菜单命令，并同步写入 `.winc/changelists.json`。
    pub(in crate::app) fn run_changelist_command(
        &mut self,
        command: MenuCommand,
        paths: Vec<PathBuf>,
    ) {
        if !self.changelists_editable() {
            return;
        }
        let Some(mut data) = self.git.commit.changelists.clone() else {
            return;
        };
        match command {
            MenuCommand::ChangelistNew | MenuCommand::ChangelistNewForFiles => {
                self.open_changelist_form(None, paths);
                return;
            }
            MenuCommand::ChangelistEdit(id) if data.get(id).is_some() => {
                self.open_changelist_form(Some(id), Vec::new());
                return;
            }
            MenuCommand::ChangelistRollback(id) => {
                self.ask_rollback(CommitGroup::for_list(id));
                return;
            }
            MenuCommand::ChangelistActive(id) if data.get(id).is_some() => data.active_id = id,
            MenuCommand::ChangelistDelete(id) if id != DEFAULT_ID && data.get(id).is_some() => {
                data.remove(id);
                for target in data.paths.values_mut().filter(|target| **target == id) {
                    *target = DEFAULT_ID;
                }
            }
            MenuCommand::ChangelistMove(id) if data.get(id).is_some() => {
                self.move_changelist_paths(&mut data, id, &paths);
            }
            _ => return,
        }
        if self.update_changelists(data) {
            self.fill_changelist_comment();
            self.reveal_commit_selection();
        }
    }

    fn move_changelist_paths(&self, data: &mut Changelists, id: u32, paths: &[PathBuf]) {
        let Some(root) = self.git.root.as_deref() else {
            return;
        };
        let paths: HashSet<&Path> = paths.iter().map(PathBuf::as_path).collect();
        for e in self.git.status.iter().flat_map(|s| &s.entries) {
            if !e.conflicted() && e.path.starts_with(root) && paths.contains(e.path.as_path()) {
                data.paths.insert(e.path.clone(), id);
            }
        }
    }

    fn open_changelist_form(&mut self, editing: Option<u32>, paths: Vec<PathBuf>) {
        let Some(root) = self.git.root.clone() else {
            return;
        };
        let mut name = TextField::default();
        let mut comment = String::new();
        if let Some(list) = editing.and_then(|id| self.git.commit.changelists.as_ref()?.get(id)) {
            name.set_text(list.title());
            comment.clone_from(&list.comment);
        }
        self.show_form_dialog(
            FormKind::Changelist {
                root,
                editing,
                paths,
            },
            name,
            DialogPart::Branch,
        );
        if let Some(dialog) = &mut self.overlays.form_dialog {
            dialog.second = TextField::default();
            dialog.second.set_text(&comment);
            dialog.checkout = false;
        }
    }

    /// 提交新建或编辑更改列表的表单，持久化后刷新备注联动与列表选中位置。
    pub(in crate::app::git) fn submit_changelist_form(
        &mut self,
        root: &Path,
        editing: Option<u32>,
        paths: &[PathBuf],
        name: String,
        comment: String,
        active: bool,
    ) {
        if self.git.root.as_deref() != Some(root) || !self.changelists_editable() {
            return;
        }
        let Some(mut data) = self.git.commit.changelists.clone() else {
            return;
        };
        if let Some(id) = editing {
            let Some(list) = data.lists.iter_mut().find(|list| list.id == id) else {
                return;
            };
            if list.title() != name {
                list.name = name;
            }
            list.comment = comment;
        } else {
            let Some(id) = (1..=u32::MAX).find(|&id| data.get(id).is_none()) else {
                return;
            };
            data.lists.push(Changelist { id, name, comment });
            if active {
                data.active_id = id;
            }
            self.move_changelist_paths(&mut data, id, paths);
        }
        if self.update_changelists(data) {
            self.close_form_dialog();
            self.fill_changelist_comment();
            self.reveal_commit_selection();
        }
    }

    /// 后台提交可能在换仓库后完成；仍按提交所在的仓库清理。
    pub(super) fn changelist_committed(&mut self, root: &Path, paths: &[PathBuf]) {
        let here = self.git.root.as_deref() == Some(root);
        let loaded = if here && self.git.commit.changelist_needs_save {
            Ok(self.git.commit.changelists.clone())
        } else {
            Changelists::read(root)
        };
        let mut data = match loaded {
            Ok(Some(data)) => data,
            Ok(None) => return,
            Err(error) => return self.changelist_error(error),
        };
        if !data.committed(paths) {
            return;
        }
        let result = data.write(root);
        if here {
            self.set_changelists(data);
            self.git.commit.changelist_comment = None;
        }
        if let Err(error) = result {
            if here {
                self.git.commit.changelist_needs_save = true;
            }
            self.changelist_error(error);
        }
    }
}
