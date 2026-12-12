//! 把文件或目录加入 `.gitignore` 或 `.git/info/exclude`，以及储藏选中的文件。

use winc_editor::git::{Change, IgnoreFile};

use super::*;
use crate::app::git::branch::Then;

/// 忽略规则覆盖的范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IgnoreKind {
    /// 这一个文件。
    File,
    /// 这一个目录。
    Directory,
    /// 与该文件扩展名相同的全部文件。
    Extension,
    /// 该文件所在的目录。
    Folder,
}

impl IgnoreKind {
    /// 返回菜单项上的文字。
    pub fn label(self) -> &'static str {
        match self {
            IgnoreKind::File => t!("menu-git-ignore-file"),
            IgnoreKind::Directory => t!("menu-git-ignore-directory"),
            IgnoreKind::Extension => t!("menu-git-ignore-extension"),
            IgnoreKind::Folder => t!("menu-git-ignore-folder"),
        }
    }
}

impl App {
    /// 返回 `path` 可以加入忽略规则的各种范围；不是当前仓库中可忽略的文件或目录时为空。
    ///
    /// 支持未跟踪条目与非冲突的已跟踪条目；没有扩展名的文件没有「此扩展名」，仓库根目录下的文件
    /// 没有「所在目录」；目录只能整个忽略。文件树中的目录按其状态判断：含有未跟踪的文件、没有
    /// 更显眼的更改时可以忽略。
    pub(in crate::app) fn ignore_kinds(&self, path: &Path) -> Vec<IgnoreKind> {
        let Some(root) = self
            .git
            .root
            .as_deref()
            .filter(|root| path.starts_with(root))
        else {
            return Vec::new();
        };
        let mut entries = self.git.status.iter().flat_map(|s| &s.entries);
        let entry = match entries.find(|e| e.path == path) {
            Some(entry) if !entry.conflicted() => entry,
            Some(_) => return Vec::new(),
            None if path != root && self.git.change_of(path) == Some(Change::Untracked) => {
                return vec![IgnoreKind::Directory];
            }
            None => return Vec::new(),
        };
        if entry.is_dir {
            return vec![IgnoreKind::Directory];
        }
        let mut kinds = vec![IgnoreKind::File];
        if path.extension().is_some() {
            kinds.push(IgnoreKind::Extension);
        }
        if path.parent().is_some_and(|dir| dir != root) {
            kinds.push(IgnoreKind::Folder);
        }
        kinds
    }

    /// 返回选中的多个路径共同支持加入忽略规则的范围。
    pub(in crate::app) fn ignore_kinds_for(&self, paths: &[PathBuf]) -> Vec<IgnoreKind> {
        let Some((first, rest)) = paths.split_first() else {
            return Vec::new();
        };
        if rest.is_empty() {
            return self.ignore_kinds(first);
        }
        let first_kinds = self.ignore_kinds(first);
        if first_kinds.is_empty() {
            return Vec::new();
        }
        let all_kinds: Vec<Vec<IgnoreKind>> = rest.iter().map(|p| self.ignore_kinds(p)).collect();
        if all_kinds.iter().any(Vec::is_empty) {
            return Vec::new();
        }
        let mut out = Vec::new();
        for kind in [IgnoreKind::File, IgnoreKind::Directory] {
            if first_kinds.contains(&kind) && all_kinds.iter().all(|k| k.contains(&kind)) {
                out.push(kind);
            }
        }
        if first_kinds.contains(&IgnoreKind::Extension)
            && let Some(ext) = first.extension()
            && rest.iter().all(|p| p.extension() == Some(ext))
        {
            out.push(IgnoreKind::Extension);
        }
        if first_kinds.contains(&IgnoreKind::Folder)
            && let Some(dir) = first.parent()
            && rest.iter().all(|p| p.parent() == Some(dir))
        {
            out.push(IgnoreKind::Folder);
        }
        out
    }

    /// 文件树中目录所属的仓库与实际路径，排除仓库根目录和 Git 元数据。
    pub(in crate::app) fn ignore_directory_target(
        &self,
        path: &Path,
    ) -> Option<(PathBuf, PathBuf)> {
        let (root, dir) = self.repo_of(path)?;
        let relative = dir.strip_prefix(&root).ok()?;
        if relative.as_os_str().is_empty()
            || relative
                .components()
                .any(|c| c.as_os_str().eq_ignore_ascii_case(OsStr::new(".git")))
        {
            return None;
        }
        Some((root, dir))
    }

    /// 文件树中直接忽略目录。首次点击时在后台检查索引，有已跟踪的文件再询问。
    pub(in crate::app) fn git_ignore_directory(
        &mut self,
        path: &Path,
        file: IgnoreFile,
        untrack: Option<bool>,
    ) {
        let Some((root, dir)) = self.ignore_directory_target(path) else {
            return;
        };
        let Some(rule) = dir
            .strip_prefix(&root)
            .ok()
            .and_then(|p| ignore_line(p, IgnoreKind::Directory))
        else {
            return;
        };
        let what = ignore_operation(file, &rule);
        self.git_operate_in(root, what, move |git, root| {
            if untrack.is_none() {
                let count = git.tracked_file_count(root, &dir)?;
                if count > 0 {
                    return Ok((rule, Then::ConfirmIgnoreDirectory(dir, file, count)));
                }
            }
            if untrack == Some(true) {
                git.ignore_and_untrack_directory(root, &dir, file, &rule)?;
            } else {
                winc_editor::git::add_ignore_rule(root, file, &rule)?;
            }
            Ok((String::new(), Then::Nothing))
        });
    }

    /// 仅添加规则时保留索引中的文件，只有明确选择停止跟踪才递归移除。
    pub(in crate::app::git) fn confirm_ignore_directory(
        &mut self,
        dir: PathBuf,
        file: IgnoreFile,
        rule: &str,
        count: usize,
    ) {
        let message = t!("git-ignore-folder-confirm", pattern = rule, count = count);
        let buttons = vec![
            AlertButton::new(t!("git-ignore-rule-only")),
            AlertButton::destructive(t!("git-ignore-untrack-button")),
            AlertButton::cancel(t!("common-cancel")),
        ];
        self.show_alert(
            &message,
            t!("git-ignore-folder-detail"),
            buttons,
            None,
            move |i, _| (i < 2).then(|| UserEvent::GitIgnoreDirectory(dir.clone(), file, i == 1)),
        );
    }

    /// 把 `path` 按范围 `kind` 写入当前仓库的忽略文件 `file`，完成后重新读取状态。
    pub(in crate::app) fn git_ignore(&mut self, path: &Path, file: IgnoreFile, kind: IgnoreKind) {
        self.git_ignore_many(vec![path.to_path_buf()], file, kind);
    }

    /// 把 `paths` 按范围 `kind` 写入当前仓库的忽略文件 `file`；含已跟踪文件时弹窗确认停止追踪。
    pub(in crate::app) fn git_ignore_many(
        &mut self,
        paths: Vec<PathBuf>,
        file: IgnoreFile,
        kind: IgnoreKind,
    ) {
        let tracked_count = self.git.status.as_ref().map_or(0, |s| {
            paths
                .iter()
                .filter(|p| {
                    s.entries
                        .iter()
                        .any(|e| &e.path == *p && !e.untracked() && !e.conflicted())
                })
                .count()
        });
        if tracked_count > 0 && self.window.handle.is_some() {
            let message = t!("git-ignore-untrack-confirm", count = tracked_count);
            let detail = t!("git-ignore-untrack-detail");
            let button = t!("git-ignore-untrack-button");
            self.show_confirm(&message, detail, button, move |ok| {
                ok.then(|| crate::app::UserEvent::GitIgnore(paths.clone(), file, kind))
            });
            return;
        }
        self.run_git_ignore(paths, file, kind);
    }

    /// 实际执行写入忽略规则与（如有）停止追踪 `git rm --cached`。
    pub(in crate::app) fn run_git_ignore(
        &mut self,
        paths: Vec<PathBuf>,
        file: IgnoreFile,
        kind: IgnoreKind,
    ) {
        let Some(root) = self.git.root.as_deref() else {
            return;
        };
        let mut rules: Vec<(String, Option<PathBuf>)> = Vec::new();
        for path in &paths {
            let Some(line) = path
                .strip_prefix(root)
                .ok()
                .and_then(|p| ignore_line(p, kind))
            else {
                continue;
            };
            if !rules.iter().any(|(existing, _)| existing == &line) {
                let dir = match kind {
                    IgnoreKind::Directory => Some(path.clone()),
                    IgnoreKind::Folder => path.parent().map(Path::to_path_buf),
                    IgnoreKind::File | IgnoreKind::Extension => None,
                };
                rules.push((line, dir));
            }
        }
        if rules.is_empty() {
            return;
        }
        let tracked: Vec<PathBuf> = self
            .git
            .status
            .as_ref()
            .map(|s| {
                paths
                    .iter()
                    .filter(|p| {
                        s.entries
                            .iter()
                            .any(|e| &e.path == *p && !e.untracked() && !e.conflicted())
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let what = if rules.len() == 1 {
            ignore_operation(file, &rules[0].0)
        } else {
            t!("git-op-ignore-many", count = rules.len())
        };
        self.git_operate(what, move |git, root| {
            for (_, dir) in &rules {
                if let Some(dir) = dir
                    && git.tracked_file_count(root, dir)? > 0
                {
                    return Err(t!("git-ignore-tracked-folder").to_owned());
                }
            }
            for (line, _) in &rules {
                winc_editor::git::add_ignore_rule(root, file, line)?;
            }
            if !tracked.is_empty() {
                git.untrack(root, &tracked)?;
            }
            Ok(String::new())
        });
    }

    /// 打开储藏的输入条，储藏 `paths` 中的文件（连同改名文件原来的路径）；说明可以为空。
    pub(in crate::app) fn ask_stash_files(&mut self, paths: Vec<PathBuf>) {
        let entries = self.git.status.iter().flat_map(|s| &s.entries);
        let mut all = Vec::new();
        for entry in entries.filter(|e| paths.contains(&e.path)) {
            all.push(entry.path.clone());
            // 新加入暂存区的文件没有原来的路径。
            all.extend(
                entry
                    .from
                    .clone()
                    .filter(|_| entry.staged != Some(Change::Added)),
            );
        }
        if all.is_empty() {
            return;
        }
        let field = crate::field::TextField::default();
        self.open_prompt(crate::app::PromptKind::StashFiles(all), field);
    }

    /// 储藏 `paths` 中的文件（含未跟踪的文件），其余的更改留在工作区；说明是 `message`。
    pub(in crate::app) fn git_stash_files(&mut self, message: &str, paths: Vec<PathBuf>) {
        let message = message.trim().to_owned();
        self.git_operate(t!("git-op-stash").into(), move |git, root| {
            git.stash_paths(root, &message, &paths)
        });
    }
}

/// 忽略单条规则时的操作提示。
fn ignore_operation(file: IgnoreFile, rule: &str) -> String {
    match file {
        IgnoreFile::Gitignore => t!("git-op-ignore", pattern = rule),
        IgnoreFile::Exclude => t!("git-op-exclude", pattern = rule),
    }
}

/// 返回把仓库内相对路径 `relative` 按范围 `kind` 写入忽略文件的一行；无法表示时为 `None`。
///
/// 文件和目录的路径以 `/` 开头，只匹配这一个位置；目录以 `/` 结尾。路径中在忽略文件里有特殊
/// 含义的字符前加反斜杠，按字面匹配。含换行符的名称无法写成一行，返回 `None`。
fn ignore_line(relative: &Path, kind: IgnoreKind) -> Option<String> {
    let slashed = |path: &Path| -> Option<String> {
        let parts = path
            .components()
            .map(|c| c.as_os_str().to_str().map(escaped));
        Some(parts.collect::<Option<Vec<_>>>()?.join("/"))
    };
    let line = match kind {
        IgnoreKind::File => format!("/{}", slashed(relative)?),
        IgnoreKind::Directory => format!("/{}/", slashed(relative)?),
        IgnoreKind::Extension => format!("*.{}", escaped(relative.extension()?.to_str()?)),
        IgnoreKind::Folder => {
            let dir = relative.parent().filter(|d| !d.as_os_str().is_empty())?;
            format!("/{}/", slashed(dir)?)
        }
    };
    (!line.contains(['\r', '\n'])).then_some(line)
}

/// 返回 `name` 在 `.gitignore` 中按字面匹配的写法：通配符、反斜杠和末尾的空格前加反斜杠。
fn escaped(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let last = name.len().saturating_sub(1);
    for (i, c) in name.char_indices() {
        let special = matches!(c, '\\' | '*' | '?' | '[' | ']') || (c == ' ' && i == last);
        if special {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests;
