//! 手机单栏下载管理页：下载弹窗的独立页面形态。
//!
//! 顶部复用设置二级页页头（返回 + 标题 + 设置），其下是搜索框、单选分组栏和
//! 下载 / 上传状态列表。筛选、状态分区和行内动作全部复用
//! `ui::overlays::downloads`，桌面弹窗与手机页保持同一口径。

use eframe::egui::{self, Sense, Ui, Vec2};

use crate::settings::Settings;
use crate::theme;
use crate::ui::components::folder_bar::Highlight;
use crate::ui::components::icons::Icon;
use crate::ui::components::settings_kit;
use crate::ui::overlays::downloads::{
    self, DownloadAction, DownloadGroup, DownloadMenu, DownloadsSnapshot,
};

const PAGE_PAD: f32 = 12.0;
const GROUP_ANIM_SECONDS: f32 = 0.18;

/// 页面只读数据快照。
pub struct DownloadsPageData<'a> {
    pub snapshot: &'a DownloadsSnapshot,
    pub now: f64,
    pub settings: &'a Settings,
    pub menu: &'a mut DownloadMenu,
}

/// 页面跨帧 UI 状态。
#[derive(Default)]
pub struct DownloadsPageState {
    query: String,
    group: DownloadGroup,
    highlight: Highlight,
    animating: bool,
}

impl DownloadsPageState {
    /// 每次重新进入页面时恢复「全部 + 空搜索」。
    pub fn reset(&mut self) {
        self.query.clear();
        self.group = DownloadGroup::All;
        self.highlight = Highlight::at(0);
        self.animating = false;
    }

    fn animate_highlight(&mut self, ctx: &egui::Context) {
        if !self.animating {
            return;
        }
        let target = self.group.index();
        self.highlight.to = target;
        let progress = ctx.animate_value_with_time(
            egui::Id::unique("downloads_mobile_group_highlight"),
            1.0,
            GROUP_ANIM_SECONDS,
        );
        self.highlight.t = progress.clamp(0.0, 1.0);
        if self.highlight.t >= 0.999 {
            self.highlight = Highlight::at(target);
            self.animating = false;
        } else {
            ctx.request_repaint();
        }
    }

    fn select_group(&mut self, group: DownloadGroup, ctx: &egui::Context) {
        if group == self.group {
            return;
        }
        self.highlight.from = self.group.index();
        self.highlight.to = group.index();
        self.highlight.t = 0.0;
        self.group = group;
        self.animating = true;
        ctx.request_repaint();
    }
}

/// 页面动作：App 只负责路由、设置跳转与既有下载动作分发。
#[derive(Debug)]
pub enum DownloadsPageAction {
    Back,
    OpenSettings,
    Download(DownloadAction),
}

/// 绘制整页并返回本帧动作。
pub fn show(
    ui: &mut Ui,
    state: &mut DownloadsPageState,
    data: DownloadsPageData<'_>,
) -> Vec<DownloadsPageAction> {
    state.animate_highlight(ui.ctx());
    let mut actions = Vec::new();
    let mut open_settings = false;
    if settings_kit::page_header(ui, "own.downloads.manager", |right| {
        right.spacing_mut().item_spacing.x = 0.0;
        let (rect, _) = right.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
        open_settings = settings_kit::icon_button(
            right,
            rect,
            "downloads_page_settings",
            Icon::Settings,
            theme::text_muted(),
        );
    }) {
        actions.push(DownloadsPageAction::Back);
    }
    if open_settings {
        actions.push(DownloadsPageAction::OpenSettings);
    }

    let min_empty_height = (ui.available_height() - 96.0).max(260.0);
    let mut download_actions = Vec::new();
    settings_kit::page_body_plain(ui, "downloads_mobile_body", |ui| {
        egui::Frame::new()
            .inner_margin(egui::Margin {
                left: PAGE_PAD as i8,
                right: PAGE_PAD as i8,
                top: 8,
                bottom: 0,
            })
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                crate::ui::components::search_bar::filter_field(
                    ui,
                    &mut state.query,
                    data.settings.folder_style,
                    ("downloads_page_search", "query"),
                );
                ui.add_space(6.0);
                if let Some(group) = downloads::group_tabs(
                    ui,
                    state.group,
                    data.settings.folder_style,
                    state.highlight,
                    "downloads_mobile",
                ) {
                    state.select_group(group, ui.ctx());
                }
                ui.add_space(10.0);
                downloads::render_sections(
                    ui,
                    data.snapshot,
                    data.now,
                    state.group,
                    &state.query,
                    data.menu,
                    &mut download_actions,
                    min_empty_height,
                );
            });
    });

    if let Some(action) = data.menu.take_action(ui.ctx()) {
        download_actions.push(action);
    }
    actions.extend(
        download_actions
            .into_iter()
            .map(DownloadsPageAction::Download),
    );
    actions
}

