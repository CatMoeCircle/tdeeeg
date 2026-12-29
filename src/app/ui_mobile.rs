//! 手机单栏的底部导航路由、个人资料根页与详情页滑动渲染。
//!
//! 这里只做动作分发、页面编排与底部渐隐背景；导航胶囊几何 / 手势在
//! `src/ui/layout/bottom_nav.rs`，各页面本身仍由各自组件绘制。

use super::*;

use eframe::egui::{self, Pos2, Rect, Ui};

use crate::ui::layout::backdrop::{self, CoverArgs};
use crate::ui::layout::bottom_nav::{
    self, BottomNavAction, BottomNavData, BottomNavLayout, BottomNavRoute, BottomNavUi,
};
use crate::ui::layout::frost;
use crate::ui::layout::shell::{self, RightPaneData};

impl App {
    /// 页面级导航统一入口：能抓旧页时延后一帧提交，抓不到就直接提交，不能阻塞导航。
    pub(crate) fn request_page_transition(
        &mut self,
        direction: crate::ui::layout::page_transition::Direction,
        apply: impl FnOnce(&mut Self) + Send + 'static,
    ) {
        self.request_page_transition_in_scope(
            direction,
            crate::ui::layout::page_transition::Scope::RightPane,
            apply,
        );
    }

    /// 显式指定滑动区域。窄屏单栏始终整卡滑动；宽屏只允许详情页移动右栏，
    /// 任何请求都不能让侧栏 / 列表 / 导航一起滑动。
    pub(crate) fn request_page_transition_in_scope(
        &mut self,
        direction: crate::ui::layout::page_transition::Direction,
        requested_scope: crate::ui::layout::page_transition::Scope,
        apply: impl FnOnce(&mut Self) + Send + 'static,
    ) {
        let scope = self.page_transition.resolve_scope(requested_scope);
        let wide_scope = !self.page_transition.is_narrow()
            && !matches!(scope, crate::ui::layout::page_transition::Scope::RightPane);
        if wide_scope {
            self.page_transition.clear();
            apply(self);
            return;
        }
        if self
            .page_transition
            .context()
            .is_some_and(|ctx| crate::ui::components::settings_kit::reduced_motion(&ctx))
        {
            self.page_transition.clear();
            apply(self);
            return;
        }
        if self.page_transition.is_applying_action() {
            apply(self);
            return;
        }
        if self.page_transition.is_busy() {
            self.page_transition.clear();
        }
        if let Err(action) = self.page_transition.begin_last(direction, scope, apply) {
            action(self);
        }
    }

    /// 桌面宽窗的下载管理器是浮层；窄窗会切到独立页面，需要与普通页面一样双向滑动。
    pub(crate) fn toggle_downloads(&mut self, ctx: &egui::Context) {
        if self.downloads_open {
            self.close_downloads(ctx);
            return;
        }
        if self.narrow_layout(ctx) {
            self.request_page_transition(
                crate::ui::layout::page_transition::Direction::Forward,
                |app| {
                    app.downloads_open = true;
                    app.downloads_menu.close();
                    app.downloads_page_was_mobile = false;
                },
            );
        } else {
            self.downloads_open = true;
            self.downloads_menu.close();
            self.downloads_page_was_mobile = false;
        }
    }

    /// 关闭下载管理器：窄屏独立页走返回动画，宽屏浮层立即关闭。
    pub(crate) fn close_downloads(&mut self, ctx: &egui::Context) {
        let close = |app: &mut Self| {
            app.downloads_open = false;
            app.downloads_menu.close();
            app.downloads_page_was_mobile = false;
        };
        if self.narrow_layout(ctx) {
            self.request_page_transition(
                crate::ui::layout::page_transition::Direction::Back,
                close,
            );
        } else {
            close(self);
        }
    }

    /// 把当前内容页的绘制整体平移 `offset`，用于桌面页面转场。
    ///
    /// 只移动实时新页；输入命中仍落在屏幕矩形内，因此调用方会在转场期间额外吞掉点击。
    pub(crate) fn with_page_offset<R>(
        &mut self,
        ui: &mut Ui,
        clip: Rect,
        offset: f32,
        draw: impl FnOnce(&mut Self, &mut Ui) -> R,
    ) -> R {
        // 始终走同一个子 Ui：ScrollArea / Panel 的持久化 ID 依赖 scope_id，不能只在
        // 动画帧临时多包一层，否则滚回旧页时状态会重置、动画结束再跳回去。
        let moving = offset.abs() >= 0.01;
        let offset = if moving { offset } else { 0.0 };
        let base = ui.available_rect_before_wrap();
        let shifted = base.translate(egui::vec2(offset, 0.0));
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("page_transition_live_page")
                .max_rect(shifted)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        child.set_clip_rect(clip.intersect(ui.clip_rect()));
        let saved_card = self.content_card;
        let saved_pane_left = self.pane_left;
        let saved_global_card = backdrop::content_card(ui.ctx());
        self.content_card = saved_card.translate(egui::vec2(offset, 0.0));
        self.pane_left = saved_pane_left + offset;
        backdrop::set_content_card(ui.ctx(), self.content_card);
        let result = draw(self, &mut child);
        self.content_card = saved_card;
        if moving {
            self.pane_left = saved_pane_left;
        }
        if let Some(card) = saved_global_card {
            backdrop::set_content_card(ui.ctx(), card);
        }
        result
    }

    /// 桌面两栏的统一绘制路径。外层始终存在，保证左栏 `Panel` 与右栏滚动区的 ID
    /// 在普通帧、整卡转场和右栏转场之间都不变化。
    pub(crate) fn draw_wide_page(
        &mut self,
        ui: &mut Ui,
        card: Rect,
        right_clip: Rect,
        outer_offset: f32,
        inner_offset: f32,
        paint_right_background: bool,
    ) -> crate::ui::layout::page_transition::UiShapeMark {
        let moving = outer_offset.abs() >= 0.01 || inner_offset.abs() >= 0.01;
        let outer_offset = if outer_offset.abs() >= 0.01 {
            outer_offset
        } else {
            0.0
        };
        let inner_offset = if inner_offset.abs() >= 0.01 {
            inner_offset
        } else {
            0.0
        };
        let base = ui.available_rect_before_wrap();
        let mut outer = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("page_transition_live_page")
                .max_rect(base.translate(egui::vec2(outer_offset, 0.0)))
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        outer.set_clip_rect(card.intersect(ui.clip_rect()));

        let saved_card = self.content_card;
        let saved_pane_left = self.pane_left;
        let saved_global_card = backdrop::content_card(ui.ctx());
        self.content_card = saved_card.translate(egui::vec2(outer_offset, 0.0));
        self.pane_left = saved_pane_left + outer_offset;
        backdrop::set_content_card(ui.ctx(), self.content_card);
        self.left_panel(&mut outer, false);

        let total_offset = outer_offset + inner_offset;
        let right_rect = outer
            .available_rect_before_wrap()
            .translate(egui::vec2(inner_offset, 0.0));
        let mut right = outer.new_child(
            egui::UiBuilder::new()
                .id_salt("page_transition_right_page")
                .max_rect(right_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        right.set_clip_rect(right_clip.intersect(ui.clip_rect()));
        self.content_card = saved_card.translate(egui::vec2(total_offset, 0.0));
        self.pane_left = saved_pane_left + total_offset;
        backdrop::set_content_card(ui.ctx(), self.content_card);
        let right_mark = self.right_pane(&mut right, false, paint_right_background);

        let resulting_pane_left = self.pane_left;
        self.content_card = saved_card;
        self.pane_left = if moving {
            saved_pane_left
        } else {
            resulting_pane_left
        };
        if let Some(card) = saved_global_card {
            backdrop::set_content_card(ui.ctx(), card);
        }
        right_mark
    }

    /// 右栏转场的快速动画帧：左栏保持实时静态绘制，右栏旧/新 UI 都来自预固化 mesh。
    pub(crate) fn draw_wide_left_static(&mut self, ui: &mut Ui, card: Rect) {
        let base = ui.available_rect_before_wrap();
        let mut outer = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("page_transition_live_page")
                .max_rect(base)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        outer.set_clip_rect(card.intersect(ui.clip_rect()));
        let saved_card = self.content_card;
        let saved_pane_left = self.pane_left;
        let saved_global_card = backdrop::content_card(ui.ctx());
        self.left_panel(&mut outer, false);
        self.content_card = saved_card;
        self.pane_left = saved_pane_left;
        if let Some(card) = saved_global_card {
            backdrop::set_content_card(ui.ctx(), card);
        }
    }

    /// 手机单栏下载详情页：绘制独立页面并分发返回 / 设置 / 下载行动作。
    pub(crate) fn downloads_page(&mut self, ui: &mut Ui) {
        let was_mobile = self.downloads_page_was_mobile;
        self.downloads_page_was_mobile = true;
        if !was_mobile {
            self.downloads_page.reset();
        }
        let snapshot = download_snapshot(&self.queue);
        let actions = {
            let mut state = std::mem::take(&mut self.downloads_page);
            let actions = crate::ui::pages::downloads_page::show(
                ui,
                &mut state,
                crate::ui::pages::downloads_page::DownloadsPageData {
                    snapshot: &snapshot,
                    now: self.clock,
                    settings: &self.settings,
                    menu: &mut self.downloads_menu,
                },
            );
            self.downloads_page = state;
            actions
        };
        let mut downloads = Vec::new();
        for action in actions {
            match action {
                crate::ui::pages::downloads_page::DownloadsPageAction::Back => {
                    self.close_downloads(ui.ctx());
                }
                crate::ui::pages::downloads_page::DownloadsPageAction::OpenSettings => {
                    self.downloads_open = false;
                    self.downloads_menu.close();
                    self.downloads_page_was_mobile = false;
                    self.route = Route::Settings;
                    self.settings_page = SettingsPage::Storage;
                    self.close_profile();
                    self.mobile_pager.clear();
                    self.account_menu_open = false;
                    self.draft_leave_chat();
                    self.set_selected_chat(None);
                    self.messages.clear();
                }
                crate::ui::pages::downloads_page::DownloadsPageAction::Download(action) => {
                    downloads.push(action);
                }
            }
        }
        if !downloads.is_empty() {
            self.handle_download_actions(downloads);
        }
    }

    /// 当前底部导航应该高亮的一级页。
    pub(crate) fn mobile_active_tab(&self) -> BottomNavRoute {
        match self.route {
            Route::Contacts => BottomNavRoute::Contacts,
            Route::Settings => BottomNavRoute::Settings,
            Route::Profile => BottomNavRoute::Profile,
            Route::Chats | Route::Archived => BottomNavRoute::Chats,
        }
    }

    /// 底部导航 / 手机标题栏（头像 + 下载）是否应显示。
    pub(crate) fn mobile_root_chrome_visible(&self, ctx: &egui::Context) -> bool {
        !self.narrow_detail_visible(self.narrow_layout(ctx))
    }

    /// 组装自己的资料页数据并打开。进入「个人资料」tab 或横向滑到它之前调用。
    pub(crate) fn ensure_mobile_profile_ready(&mut self) {
        if self
            .profile_page
            .as_ref()
            .is_some_and(|page| page.kind == ProfileKind::Own)
        {
            self.profile_root_tab = true;
            return;
        }
        // 需要跨调用拥有头像快照：for_self 接管所有权，open_profile 再存入资料页。
        let photo = self.self_photo.clone();
        let data = profile_store::for_self(&self.profile, photo, self.self_user_id);
        self.open_profile_now(data);
        self.profile_root_tab = true;
    }

    /// 把「当前一级页」切到 target。`keep_profile` = 正在从个人资料页滑出，
    /// 旧页还要参与本段动画，等过渡结束再清理（见 finish_mobile_transition）。
    fn apply_mobile_tab_state(&mut self, target: BottomNavRoute, keep_profile: bool) {
        match target {
            BottomNavRoute::Chats => {
                if !keep_profile {
                    self.close_profile();
                    self.draft_leave_chat();
                    self.set_selected_chat(None);
                }
                self.profile_root_tab = keep_profile;
                self.route = Route::Chats;
            }
            BottomNavRoute::Contacts => {
                if !keep_profile {
                    self.close_profile();
                }
                self.profile_root_tab = keep_profile;
                self.route = Route::Contacts;
            }
            BottomNavRoute::Settings => {
                if !keep_profile {
                    self.close_profile();
                }
                self.profile_root_tab = keep_profile;
                self.settings_page = SettingsPage::Home;
                self.route = Route::Settings;
            }
            BottomNavRoute::Profile => {
                self.ensure_mobile_profile_ready();
                self.settings_page = SettingsPage::Home;
                self.route = Route::Profile;
            }
        }
    }

    /// 点击底部导航：根页面之间直接切换，不播放整页滑动。
    pub(crate) fn switch_mobile_tab(&mut self, target: BottomNavRoute) {
        if self.mobile_active_tab() == target {
            return;
        }
        let keep_profile = false;
        self.mobile_pager.clear();
        if target == BottomNavRoute::Profile {
            self.ensure_mobile_profile_ready();
        }
        self.apply_mobile_tab_state(target, keep_profile);
        self.finish_mobile_transition();
    }

    /// 窄屏详情页（会话 / 设置二级页 / 他人资料等）直达自己的「个人资料」根页。
    /// 个人资料是详情页，由外层转场滑入；根 tab 本身不滑动。
    pub(crate) fn switch_to_mobile_profile_root_from_detail(&mut self) {
        self.downloads_open = false;
        self.downloads_menu.close();
        self.downloads_page_was_mobile = false;
        self.save_reading_position();
        self.draft_leave_chat();
        self.set_selected_chat(None);
        self.messages.clear();
        self.messages_loaded = false;
        self.thread = None;
        self.topics.panel = None;
        self.topics.current = None;
        self.close_group_edit();
        self.close_profile();
        self.settings_page = SettingsPage::Home;
        self.route = Route::Profile;
        self.mobile_pager.clear();
        self.ensure_mobile_profile_ready();
        self.profile_root_tab = true;
        self.account_menu_open = false;
    }

    /// 根 tab 直接切换后的资料页状态收尾。
    pub(crate) fn finish_mobile_transition(&mut self) {
        if self.profile_root_tab && self.route != Route::Profile {
            self.close_profile();
        }
        if self.route == Route::Profile && self.profile_page.is_none() {
            self.ensure_mobile_profile_ready();
        }
    }

    /// 在底部浮层子 UI 里画悬浮胶囊并处理点击（页面内容之后调用，压在渐隐带之上）。
    pub(crate) fn mobile_bottom_nav(
        &mut self,
        ui: &mut Ui,
        active: BottomNavRoute,
        layout: &BottomNavLayout,
    ) {
        let mut state = BottomNavUi;
        let actions = {
            let data = BottomNavData {
                active,
                profile_name: &self.profile.0,
                profile_accent: self.profile.2,
                profile_photo: self.self_photo.as_ref(),
                liquid_glass: self.settings.appearance_extra.liquid_glass,
            };
            bottom_nav::show(ui, &mut state, &data, layout)
        };
        for action in actions {
            match action {
                BottomNavAction::Navigate(route) => self.switch_mobile_tab(route),
                // 触摸长按「个人资料」：打开账号切换浮层，页面路由保持不动。
                BottomNavAction::OpenAccountMenu => self.account_menu_open = true,
            }
        }
    }

    /// 画单个根页面（可带横向偏移）。
    ///
    /// 个人资料页是整页卡片 + 自身内容布局，不需要底部渐隐背景，直接在它上面浮胶囊。
    fn render_mobile_root_page(&mut self, ui: &mut Ui, page: BottomNavRoute, offset_x: f32) {
        // 必须用面板分配后的可用区，不能用 max_rect（会包含标题栏）。
        let base = ui.available_rect_before_wrap();
        let rect = base.translate(egui::vec2(offset_x, 0.0));
        let content_rect = mobile_page_content_rect(page, rect);
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("mobile_root_page", page.index()))
                .max_rect(content_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        // Android 竖屏无顶部栏：内容布局仍从状态栏安全区下沿开始（content_rect.top），
        // 但裁剪上沿放到内容卡片顶边，让页面的背景层能铺进状态栏后面（见 right_pane_backdrop
        // 与 Settings 分支的背景铺法）；否则状态栏那条会露出卡片底色，形成色带。
        let clip_top = self.content_card.top().min(base.top());
        child.set_clip_rect(
            egui::Rect::from_min_max(egui::pos2(base.left(), clip_top), base.max)
                .intersect(ui.clip_rect()),
        );
        // 平移页面时，会话列表页头毛玻璃 / 资料页顶部渐隐带要按平移后的卡片取背景；
        // 否则旧页滑到一半，毛玻璃还停在未平移的位置。
        let saved_card = self.content_card;
        let saved_pane_left = self.pane_left;
        let saved_global_card = backdrop::content_card(ui.ctx());
        self.content_card = saved_card.translate(egui::vec2(offset_x, 0.0));
        self.pane_left = rect.right();
        backdrop::set_content_card(ui.ctx(), self.content_card);
        match page {
            BottomNavRoute::Chats => {
                self.chat_list_body_for(&mut child, true, "FilterChats");
            }
            BottomNavRoute::Contacts => {
                self.contacts_body(&mut child);
            }
            BottomNavRoute::Settings => {
                self.settings_body(&mut child);
            }
            BottomNavRoute::Profile => {
                self.profile_ui.root_tab = self.profile_root_tab
                    && self.profile_backstack.is_empty()
                    && self
                        .profile_page
                        .as_ref()
                        .is_some_and(|page| page.kind == ProfileKind::Own);
                let pane_left = {
                    let data = RightPaneData {
                        route: shell::ShellRoute::Profile,
                        standalone: true,
                        settings: &self.settings,
                        chat_background: None,
                        profile_page: true,
                        group_edit: false,
                        fullscreen_backdrop: backdrop::fullscreen_active(&self.settings),
                        // 转场只移动 UI；背景仍按整页宽度绘制，避免可见裁剪变化时
                        // cover 随宽度重算而缩放拉伸。
                        page_rect: Some(rect),
                    };
                    shell::right_pane_backdrop(&mut child, &data, false)
                };
                self.pane_left = pane_left;
                self.profile_body(&mut child);
            }
        }
        self.content_card = saved_card;
        self.pane_left = saved_pane_left;
        if let Some(card) = saved_global_card {
            backdrop::set_content_card(ui.ctx(), card);
        }
    }

    /// 根页面内容区：根 tab 直接切换，不再同时绘制两页滑动。
    pub(crate) fn render_mobile_root(
        &mut self,
        ui: &mut Ui,
        fade_height: f32,
        paint_background: bool,
    ) -> crate::ui::layout::page_transition::UiShapeMark {
        let base = ui.available_rect_before_wrap();
        let background_page = self.mobile_active_tab();
        if paint_background {
            self.paint_mobile_root_background(ui, base, background_page);
            if fade_height > 0.5 {
                paint_bottom_fade(
                    ui,
                    base,
                    background_page,
                    &self.settings,
                    self.theme.content_bg(),
                    fade_height,
                );
            }
        }
        // 背景 / 渐隐带固定在根层，快照只抓其上的页面 UI。
        let mark = crate::ui::layout::page_transition::PageTransition::mark_ui_start(ui.ctx());
        let active = self.mobile_active_tab();
        self.render_mobile_root_page(ui, active, 0.0);
        mark
    }

    fn paint_mobile_root_background(&mut self, ui: &mut Ui, base: Rect, page: BottomNavRoute) {
        match page {
            BottomNavRoute::Settings => {
                let bg_rect = egui::Rect::from_min_max(
                    egui::pos2(base.left(), self.content_card.top().min(base.top())),
                    egui::pos2(base.right(), self.content_card.bottom().max(base.bottom())),
                );
                ui.painter().rect_filled(bg_rect, 0.0, theme::settings_bg());
            }
            BottomNavRoute::Profile => {
                self.paint_right_pane_backdrop_static(ui, self.content_card, true, true);
            }
            BottomNavRoute::Chats | BottomNavRoute::Contacts => {}
        }
    }
}

/// 底部渐隐带：从透明平滑过渡到页面底色（与顶部栏的页头渐隐同一套观感）。
///
/// 会话 / 联系人页重放卡片背景（含纯色、渐变、图片 / 视频壁纸）；设置页本身是
/// 不透明的 `settings_bg`，直接用同色竖向 alpha 渐变；个人资料页不加渐隐背景。
fn paint_bottom_fade(
    ui: &Ui,
    page_rect: Rect,
    page: BottomNavRoute,
    settings: &Settings,
    content_bg: eframe::egui::Color32,
    fade_height: f32,
) {
    if !page_has_bottom_fade(page) || fade_height <= 0.5 || page_rect.height() <= 1.0 {
        return;
    }
    let top = (page_rect.bottom() - fade_height).max(page_rect.top());
    let target = Rect::from_min_max(
        Pos2::new(page_rect.left(), top),
        Pos2::new(page_rect.right(), page_rect.bottom()),
    );
    if page == BottomNavRoute::Settings {
        paint_vertical_fade(ui, target, theme::settings_bg());
    } else {
        // 和顶部页头同一套：纯磨砂，coverage 从上沿 0 线性升到下沿 1（越靠下越糊），
        // 直接模糊已画好的页面内容，颜色天然与背景一致。
        let mut pass = frost::BackdropPass::new(target, 0.0, BOTTOM_FADE_BLUR);
        pass.coverage_top = 0.0;
        pass.coverage_bottom = 1.0;
        let frosted = ui
            .ctx()
            .data(|d| d.get_temp::<frost::Frost>(frost::handle_id()))
            .is_some_and(|frost| frost.frost_passes(ui, &[pass]));
        // 毛玻璃不可用（老显卡 / 无 GL3.3）：退回背景色 alpha 渐隐。
        if !frosted {
            backdrop::paint_cover(CoverArgs {
                ui,
                full: page_rect,
                target,
                corners: egui::CornerRadius::ZERO,
                settings,
                content_bg,
                alpha_top: 0,
                alpha_bottom: 0xff,
            });
        }
    }
}

/// 底部渐隐带的模糊半径，与会话页页头的 HEADER_BLUR 保持一致。
const BOTTOM_FADE_BLUR: f32 = 24.0;

fn page_has_bottom_fade(page: BottomNavRoute) -> bool {
    page != BottomNavRoute::Profile
}

/// 手机满宽卡片不再经过左栏 Frame 的 4pt 外缝；会话页的搜索框与列表内容仍保留
/// 页边距（4pt 外缝 + 4pt 内容边距 = 8pt），只收内容不缩背景。
const CHAT_SIDE_MARGIN: f32 = 8.0;

fn mobile_page_content_rect(page: BottomNavRoute, rect: Rect) -> Rect {
    if page != BottomNavRoute::Chats {
        return rect;
    }
    Rect::from_min_max(
        Pos2::new(rect.left() + CHAT_SIDE_MARGIN, rect.top()),
        Pos2::new(rect.right() - CHAT_SIDE_MARGIN, rect.bottom()),
    )
}

pub(super) fn download_snapshot(
    queue: &crate::tdlib::queue::RequestQueue,
) -> crate::ui::overlays::downloads::DownloadsSnapshot {
    #[cfg(debug_assertions)]
    {
        crate::ui::overlays::downloads::debug_demo_snapshot().unwrap_or_else(|| {
            crate::ui::overlays::downloads::DownloadsSnapshot::from_value(&queue.snapshot())
        })
    }
    #[cfg(not(debug_assertions))]
    {
        crate::ui::overlays::downloads::DownloadsSnapshot::from_value(&queue.snapshot())
    }
}

fn paint_vertical_fade(ui: &Ui, rect: Rect, color: eframe::egui::Color32) {
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    let step = 2.0_f32;
    let mut mesh = egui::epaint::Mesh::default();
    let mut y = rect.top();
    while y < rect.bottom() {
        let y1 = (y + step).min(rect.bottom());
        let alpha = |pos_y: f32| {
            let t = ((pos_y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0);
            let eased = t * t * (3.0 - 2.0 * t);
            eframe::egui::Color32::from_rgba_unmultiplied(r, g, b, (eased * 255.0).round() as u8)
        };
        let c0 = alpha(y);
        let c1 = alpha(y1);
        let i = mesh.vertices.len() as u32;
        mesh.colored_vertex(Pos2::new(rect.left(), y), c0);
        mesh.colored_vertex(Pos2::new(rect.right(), y), c0);
        mesh.colored_vertex(Pos2::new(rect.left(), y1), c1);
        mesh.colored_vertex(Pos2::new(rect.right(), y1), c1);
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 1, i + 3, i + 2);
        y = y1;
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}
