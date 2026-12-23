//! 项目标签栏的鼠标交互，以及前台项目接管系统窗口时的配套更新。

use winit::event::{MouseButton, MouseScrollDelta};

use super::*;
use crate::icons;
use crate::winc::{ProjectRequest, Request, WindowKey};

/// 前台项目所持有的顶部项目标签栏状态（仅在包含两个及以上项目时显示）。
#[derive(Default)]
pub(crate) struct ProjectTabs {
    /// 当前窗口内各项目的 `(项目编号, 显示名称)` 列表，按从左到右顺序排列。
    pub(crate) labels: Vec<(WindowKey, String)>,
    /// 鼠标按下或拖拽中的项目标签状态。
    press: Option<Press>,
    /// 标签栏水平滚动偏移量（逻辑像素）。
    scroll: f32,
}

struct Press {
    key: WindowKey,
    origin: (f32, f32),
    close: bool,
    moving: bool,
}

impl ProjectTabs {
    /// 当前窗口包含两个及以上项目时才显示顶部项目标签栏。
    pub(crate) fn visible(&self) -> bool {
        self.labels.len() > 1
    }

    /// 是否正在按下或拖拽某个项目标签。
    pub(in crate::app) fn dragging(&self) -> bool {
        self.press.as_ref().is_some_and(|p| !p.close)
    }

    /// 若正在拖动项目标签排序或拆窗，返回被拖动的项目编号。
    pub(crate) fn lifted(&self) -> Option<WindowKey> {
        self.press.as_ref().filter(|p| p.moving).map(|p| p.key)
    }
}

impl App {
    /// 返回在顶部项目标签栏展示的项目名称。
    pub(crate) fn project_tab_name(&self) -> String {
        self.session_key()
            .as_deref()
            .map_or_else(
                || winc_i18n::t!("workspace-project-untitled").into(),
                winc_editor::display_name,
            )
            .into_owned()
    }

    pub(crate) fn set_project_tabs(&mut self, labels: Vec<(WindowKey, String)>) {
        if self.project_tabs.labels != labels {
            self.project_tabs.labels = labels;
            self.relayout();
            self.reveal_project_tab();
            self.request_redraw();
        }
    }

    /// 转交系统窗口相关资源，保留各项目自己的编辑器、终端、后台任务和事件代理。
    pub(crate) fn transfer_window(&mut self, next: &mut App) {
        let inside = self.pointer.cursor_inside;
        self.cursor_left();
        self.update_foreground(false);
        let frame = self.window.frame.clone();
        next.pointer.mouse = self.pointer.mouse;
        next.pointer.cursor_inside = inside;
        next.pointer.modifiers = self.pointer.modifiers;
        std::mem::swap(&mut self.window, &mut next.window);
        self.window.frame = frame;
        self.window.focused = false;
        std::mem::swap(&mut self.frame.renderer, &mut next.frame.renderer);
        #[cfg(any(target_os = "macos", windows))]
        std::mem::swap(&mut self.frame.display_link, &mut next.frame.display_link);
        #[cfg(target_os = "macos")]
        std::mem::swap(&mut self.link.traffic_lights, &mut next.link.traffic_lights);
        #[cfg(windows)]
        std::mem::swap(&mut self.touch.window_input, &mut next.touch.window_input);
        next.project_tabs.scroll = self.project_tabs.scroll;
        self.project_tabs = ProjectTabs::default();
        next.sync_zoom();
        next.update_window_title();
        next.update_foreground(next.window.focused && !next.unseen());
        #[cfg(windows)]
        next.sync_window_input();
        next.relayout();
        next.request_redraw();
    }

    pub(crate) fn release_project_window(&mut self) {
        self.cursor_left();
        self.update_foreground(false);
        self.frame.renderer = None;
        #[cfg(any(target_os = "macos", windows))]
        {
            self.frame.display_link = None;
        }
        #[cfg(target_os = "macos")]
        {
            self.link.traffic_lights = None;
        }
        #[cfg(windows)]
        {
            self.touch.window_input = None;
        }
        self.window.handle = None;
        self.window.focused = false;
        self.project_tabs = ProjectTabs::default();
    }

    pub(crate) fn project_tab_pointer(&self) -> (f32, f32) {
        self.pointer.mouse
    }

    fn project_tab_track(&self) -> (Rect, Rect, f32, f32) {
        let bar = self.layout.project_bar;
        let start = crate::layout::first_button_x(icons::SIDEBAR_WIDTH).max(bar.x + TAB_GAP);
        let right = if self.layout.controls.w > 0.0 {
            self.layout.controls.x - TAB_GAP
        } else {
            bar.right() - TAB_GAP
        };
        let plus = Rect::new(
            right - BUTTON,
            bar.y + (bar.h - BUTTON) / 2.0,
            BUTTON,
            BUTTON,
        );
        let view = Rect::new(start, plus.y, (plus.x - TAB_GAP - start).max(0.0), BUTTON);
        let count = self.project_tabs.labels.len().max(1) as f32;
        let width = (view.w / count - TAB_GAP).clamp(110.0, 220.0);
        let max_scroll = (count * (width + TAB_GAP) - TAB_GAP - view.w).max(0.0);
        (view, plus, width, max_scroll)
    }

    pub(crate) fn project_tab_geometry(
        &self,
    ) -> (impl Iterator<Item = (WindowKey, Rect)> + '_, Rect, Rect) {
        let (view, plus, width, max_scroll) = self.project_tab_track();
        let start = view.x - self.project_tabs.scroll.min(max_scroll);
        let tabs = self
            .project_tabs
            .labels
            .iter()
            .enumerate()
            .map(move |(i, (key, _))| {
                (
                    *key,
                    Rect::new(start + i as f32 * (width + TAB_GAP), plus.y, width, BUTTON),
                )
            });
        (tabs, plus, view)
    }

    pub(super) fn reveal_project_tab(&mut self) {
        let Some(active) = self
            .project_tabs
            .labels
            .iter()
            .position(|(key, _)| Some(*key) == self.link.key)
        else {
            self.project_tabs.scroll = 0.0;
            return;
        };
        let (view, _, width, max) = self.project_tab_track();
        let left = active as f32 * (width + TAB_GAP);
        let right = left + width;
        let scroll = self.project_tabs.scroll.min(left).max(right - view.w);
        self.project_tabs.scroll = scroll.clamp(0.0, max);
    }

    pub(in crate::app) fn project_tab_wheel(&mut self, delta: MouseScrollDelta) -> bool {
        let (x, y) = self.pointer.mouse;
        if !self.project_tabs.visible() || !self.layout.project_bar.contains(x, y) {
            return false;
        }
        let (_, _, _, max) = self.project_tab_track();
        let motion = match delta {
            MouseScrollDelta::LineDelta(x, y) => (x + y) * 32.0,
            MouseScrollDelta::PixelDelta(p) => {
                let scale = self.frame.renderer.as_ref().map_or(1.0, |r| r.scale());
                if p.x.abs() > p.y.abs() {
                    p.x as f32 / scale
                } else {
                    p.y as f32 / scale
                }
            }
        };
        self.project_tabs.scroll = (self.project_tabs.scroll.min(max) - motion).clamp(0.0, max);
        self.request_redraw();
        true
    }

    pub(crate) fn project_tab_close_rect(tab: Rect) -> Rect {
        let size = 16.0_f32.min(tab.w);
        Rect::new(
            tab.right() - size - (tab.w - size).min(6.0),
            tab.y + (tab.h - size) / 2.0,
            size,
            size,
        )
    }

    pub(in crate::app) fn request_project(&self, request: ProjectRequest) {
        self.link.shared.request(Request::Project(request));
    }

    pub(in crate::app) fn project_tab_press(
        &mut self,
        button: MouseButton,
        at: (f32, f32),
    ) -> bool {
        if !self.project_tabs.visible()
            || self.settings.open
            || self.overlays.form_dialog.is_some()
            || self.closing_pending()
            || !self.layout.project_bar.contains(at.0, at.1)
            || self.window_control_at(at.0, at.1).is_some()
        {
            return false;
        }
        let (tab, plus) = {
            let (mut tabs, plus, view) = self.project_tab_geometry();
            (
                tabs.find(|(_, rect)| rect.intersect(view).contains(at.0, at.1)),
                plus,
            )
        };
        let context = button == MouseButton::Right
            || (cfg!(target_os = "macos")
                && button == MouseButton::Left
                && self.pointer.modifiers.control_key());
        if let Some((key, rect)) = tab {
            if context {
                self.open_context_menu(
                    crate::app::input::context_menu::MenuTarget::ProjectTab(key),
                    at,
                );
            } else if matches!(button, MouseButton::Left | MouseButton::Middle) {
                let close = button == MouseButton::Middle
                    || Self::project_tab_close_rect(rect).contains(at.0, at.1);
                self.project_tabs.press = Some(Press {
                    key,
                    origin: at,
                    close,
                    moving: false,
                });
            }
            return true;
        }
        if plus.contains(at.0, at.1) {
            if button == MouseButton::Left {
                self.pick(Pick::ProjectTab);
            }
            return true;
        }
        false
    }

    pub(in crate::app) fn project_tab_motion(&mut self, at: (f32, f32)) -> bool {
        let Some(press) = &mut self.project_tabs.press else {
            return false;
        };
        if !press.close {
            let dx = at.0 - press.origin.0;
            let dy = at.1 - press.origin.1;
            press.moving |= dx.abs().max(dy.abs()) >= workspace::tab_drag::THRESHOLD;
        }
        self.request_redraw();
        true
    }

    pub(in crate::app) fn project_tab_release(&mut self, button: MouseButton) -> bool {
        if !matches!(button, MouseButton::Left | MouseButton::Middle) {
            return false;
        }
        let Some(press) = self.project_tabs.press.take() else {
            return false;
        };
        let (x, y) = self.pointer.mouse;
        let tab = {
            let (mut tabs, _, view) = self.project_tab_geometry();
            tabs.find(|(_, rect)| rect.intersect(view).contains(x, y))
        };
        if press.close {
            if tab.is_some_and(|(key, _)| key == press.key) {
                self.request_project(ProjectRequest::Close(press.key));
            }
        } else if !press.moving {
            self.request_project(ProjectRequest::Select(press.key));
        } else if !self.pointer.cursor_inside
            || !self.layout.window.contains(x, y)
            || !self.under_cursor()
        {
            self.request_project(ProjectRequest::Detach(press.key));
        } else if let Some((target, _)) = tab {
            self.request_project(ProjectRequest::Reorder(press.key, target));
        }
        self.request_redraw();
        true
    }
}
