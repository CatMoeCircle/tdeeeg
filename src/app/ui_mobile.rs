//! 手机单栏的底部导航路由、个人资料根页与整页左右滑动渲染。
//!
//! 这里只做动作分发、页面编排与底部渐隐背景；导航胶囊几何 / 手势在
//! `src/ui/layout/bottom_nav.rs`，各页面本身仍由各自组件绘制。

use super::*;

use eframe::egui::{self, Pos2, Rect, Ui};

use crate::ui::layout::backdrop::{self, CoverArgs};
use crate::ui::layout::bottom_nav::{
    self, BottomNavAction, BottomNavData, BottomNavLayout, BottomNavRoute, BottomNavUi, PageSlide,
};
use crate::ui::layout::frost;
use crate::ui::layout::shell::{self, RightPaneData};

impl App {
    /// 当前底部导航应该高亮的一级页。
    pub(crate) fn mobile_active_tab(&self) -> BottomNavRoute {
        match self.route {
            Route::Contacts => BottomNavRoute::Contacts,
            Route::Settings => BottomNavRoute::Settings,
            Route::Profile => BottomNavRoute::Profile,
            Route::Chats | Route::Archived => BottomNavRoute::Chats,
        }
    }

    /// 对话列表当前属于嵌套的多个分组页时，把 `(当前分组, 分组总数)` 交给整页手势：
    /// 未到最后一页的左右滑优先切分组，只有最后一页继续左滑才切到底部导航。
    /// 搜索态 / 话题面板 / 单个分组不构成嵌套翻页，保持整页导航原行为。
    pub(crate) fn mobile_chat_folders_for_swipe(&self) -> Option<(usize, usize)> {
        if self.route != Route::Chats
            || self.narrow_detail_visible()
            || self.search_mode
            || self.topics.panel.is_some()
        {
            return None;
        }
        let count = self.folder_tabs.len();
        if count <= 1 {
            return None;
        }
        Some((self.active_tab.min(count - 1), count))
    }

    /// 底部导航 / 手机标题栏（头像 + 下载）是否应显示。
    pub(crate) fn mobile_root_chrome_visible(&self) -> bool {
        self.mobile_pager.is_animating() || !self.narrow_detail_visible()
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
        self.open_profile(data);
        self.profile_root_tab = true;
    }

    /// 把「当前一级页」切到 target。`keep_profile` = 正在从个人资料页滑出，
    /// 旧页还要参与本段动画，等过渡结束再清理（见 finish_mobile_transition）。
    fn apply_mobile_tab_state(&mut self, target: BottomNavRoute, keep_profile: bool) {
        match target {
            BottomNavRoute::Chats => {
                if !keep_profile {
                    self.close_profile();
                    self.selected_chat = None;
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

    /// 点击底部导航：先把状态切到目标页，再播放整页左右滑动。
    pub(crate) fn switch_mobile_tab(&mut self, target: BottomNavRoute, now: f64) {
        let from = self.mobile_active_tab();
        if from == target {
            return;
        }
        let keep_profile = from == BottomNavRoute::Profile && target != BottomNavRoute::Profile;
        self.mobile_pager.clear();
        if target == BottomNavRoute::Profile {
            self.ensure_mobile_profile_ready();
        }
        self.apply_mobile_tab_state(target, keep_profile);
        self.mobile_pager.animate_to(from, target, now);
    }

    /// 横向滑动手势松手并越过阈值：路由立即切到目标页，页面跟手补完剩余动画。
    pub(crate) fn commit_mobile_swipe(&mut self, target: BottomNavRoute) {
        let from = self
            .mobile_pager
            .page_slide()
            .map(|slide| slide.from)
            .unwrap_or_else(|| self.mobile_active_tab());
        if from == target {
            return;
        }
        let keep_profile = from == BottomNavRoute::Profile && target != BottomNavRoute::Profile;
        if target == BottomNavRoute::Profile {
            self.ensure_mobile_profile_ready();
        }
        self.apply_mobile_tab_state(target, keep_profile);
    }

    /// 滑动 / 点击过渡结束后清掉只为旧页保留的资料页预览。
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
            };
            bottom_nav::show(ui, &mut state, &data, layout)
        };
        let now = ui.ctx().input(|input| input.time);
        for action in actions {
            match action {
                BottomNavAction::Navigate(route) => self.switch_mobile_tab(route, now),
                // 触摸长按「个人资料」：打开账号切换浮层，页面路由保持不动。
                BottomNavAction::OpenAccountMenu => self.account_menu_open = true,
            }
        }
    }

    /// 画单个根页面（可带横向偏移），并在底部盖一层从透明到页面底色的渐隐带。
    ///
    /// 个人资料页是整页卡片 + 自身内容布局，不需要底部渐隐背景，直接在它上面浮胶囊。
    fn render_mobile_root_page(
        &mut self,
        ui: &mut Ui,
        page: BottomNavRoute,
        offset_x: f32,
        fade_height: f32,
    ) {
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
                self.chat_list_body_for(&mut child, true, "会话");
            }
            BottomNavRoute::Contacts => {
                self.contacts_body(&mut child);
            }
            BottomNavRoute::Settings => {
                // 背景同样铺到卡片顶边（状态栏后面），内容仍从安全区下沿起排。
                let bg_rect = egui::Rect::from_min_max(
                    egui::pos2(rect.left(), self.content_card.top().min(rect.top())),
                    rect.max,
                );
                child
                    .painter()
                    .rect_filled(bg_rect, 0.0, theme::settings_bg());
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
                        profile_page: true,
                        group_edit: false,
                        fullscreen_backdrop: backdrop::fullscreen_active(&self.settings),
                        // 整页滑动时 child 的可见裁剪只覆盖屏幕内的一截；背景必须按整页宽度画，
                        // 否则 cover 会跟着可见宽度逐帧重算，壁纸在滑入瞬间被缩放拉伸。
                        page_rect: Some(rect),
                    };
                    shell::right_pane_backdrop(&mut child, &data)
                };
                self.pane_left = pane_left;
                self.profile_body(&mut child);
            }
        }
        paint_bottom_fade(
            &child,
            rect,
            page,
            &self.settings,
            self.theme.content_bg(),
            fade_height,
        );
        self.content_card = saved_card;
        self.pane_left = saved_pane_left;
        if let Some(card) = saved_global_card {
            backdrop::set_content_card(ui.ctx(), card);
        }
    }

    /// 根页面内容区：没有滑动时画当前页；滑动 / 补完动画时同时画两页并裁在视口内。
    pub(crate) fn render_mobile_root(
        &mut self,
        ui: &mut Ui,
        slide: Option<PageSlide>,
        fade_height: f32,
    ) {
        if let Some(slide) = slide {
            if (slide.from == BottomNavRoute::Profile || slide.to == BottomNavRoute::Profile)
                && !self
                    .profile_page
                    .as_ref()
                    .is_some_and(|page| page.kind == ProfileKind::Own)
            {
                self.ensure_mobile_profile_ready();
            }
            let base = ui.available_rect_before_wrap();
            let width = base.width();
            let from_x = slide.offset_for(slide.from, width).unwrap_or(0.0);
            let to_x = slide.offset_for(slide.to, width).unwrap_or(0.0);
            let mut pages = [(slide.from, from_x), (slide.to, to_x)];
            if from_x > to_x {
                pages.swap(0, 1);
            }
            for (page, offset) in pages {
                self.render_mobile_root_page(ui, page, offset, fade_height);
            }
            // 过渡期间吞掉页面上的点击，避免旧页 / 半露的新页被误触。
            let _ = ui.interact(
                base,
                ui.scope_id().with("mobile_page_slide_lock"),
                egui::Sense::click(),
            );
        } else {
            let active = self.mobile_active_tab();
            self.render_mobile_root_page(ui, active, 0.0, fade_height);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::layout::bottom_nav::BottomNavRoute;

    #[test]
    fn switching_to_profile_keeps_it_as_a_root_tab_and_cleans_up_after_slide_out() {
        let mut app = App::new_headless();
        app.route = Route::Chats;
        app.switch_mobile_tab(BottomNavRoute::Profile, 0.0);
        assert_eq!(app.route, Route::Profile);
        assert!(app.profile_root_tab);
        assert!(app.profile_page.is_some());
        assert!(
            !app.narrow_detail_visible(),
            "个人资料是底部导航一级页，不应被当成详情页把导航藏掉"
        );
        assert!(app.mobile_pager.is_animating());

        app.switch_mobile_tab(BottomNavRoute::Contacts, 1.0);
        assert_eq!(app.route, Route::Contacts);
        assert!(
            app.profile_page.is_some(),
            "滑出动画还要画旧资料页，不能一松手就清空"
        );
        app.finish_mobile_transition();
        assert!(app.profile_page.is_none());
        assert!(!app.profile_root_tab);
        assert!(!app.narrow_detail_visible());
    }

    #[test]
    fn profile_page_skips_bottom_fade_other_tabs_keep_it() {
        assert!(!page_has_bottom_fade(BottomNavRoute::Profile));
        assert!(page_has_bottom_fade(BottomNavRoute::Chats));
        assert!(page_has_bottom_fade(BottomNavRoute::Contacts));
        assert!(page_has_bottom_fade(BottomNavRoute::Settings));
    }

    #[test]
    fn mobile_chat_page_keeps_horizontal_margins_for_search_and_list() {
        let full = Rect::from_min_size(Pos2::new(10.0, 40.0), egui::vec2(390.0, 700.0));
        let chats = mobile_page_content_rect(BottomNavRoute::Chats, full);
        assert_eq!(chats.left() - full.left(), CHAT_SIDE_MARGIN);
        assert_eq!(full.right() - chats.right(), CHAT_SIDE_MARGIN);
        assert_eq!(chats.top(), full.top());
        assert_eq!(chats.bottom(), full.bottom());

        // 联系人 / 设置 / 个人资料保持原有整幅布局，避免连带改变其页面内边距。
        for page in [
            BottomNavRoute::Contacts,
            BottomNavRoute::Settings,
            BottomNavRoute::Profile,
        ] {
            assert_eq!(mobile_page_content_rect(page, full), full);
        }
    }

    #[test]
    fn mobile_chat_folder_gate_tracks_active_folder_and_list_state() {
        let mut app = App::new_headless();
        app.route = Route::Chats;
        app.active_tab = 0;
        app.folder_tabs = vec![
            crate::ui::pages::chat_list::main_tab(),
            crate::ui::pages::chat_list::main_tab(),
            crate::ui::pages::chat_list::main_tab(),
        ];
        assert_eq!(app.mobile_chat_folders_for_swipe(), Some((0, 3)));
        app.active_tab = 2;
        assert_eq!(app.mobile_chat_folders_for_swipe(), Some((2, 3)));
        // 搜索态 / 非对话路由 / 详情页都不构成列表分组翻页，交回整页导航默认判断。
        app.search_mode = true;
        assert_eq!(app.mobile_chat_folders_for_swipe(), None);
        app.search_mode = false;
        app.route = Route::Contacts;
        assert_eq!(app.mobile_chat_folders_for_swipe(), None);
        app.route = Route::Chats;
        app.selected_chat = Some(42);
        assert_eq!(app.mobile_chat_folders_for_swipe(), None);
        // 单个分组没有嵌套页。
        app.selected_chat = None;
        app.folder_tabs.truncate(1);
        assert_eq!(app.mobile_chat_folders_for_swipe(), None);
    }

    #[test]
    fn archived_list_is_a_detail_page_without_bottom_nav_and_back_returns_to_chats() {
        let mut app = App::new_headless();
        app.view = AuthView::Main;
        app.route = Route::Archived;
        assert!(app.narrow_detail_visible());
        let ctx = egui::Context::default();
        assert!(app.handle_android_back(&ctx));
        assert_eq!(app.route, Route::Chats);
    }

    fn run_with_screen(ctx: &egui::Context, width: f32, mut body: impl FnMut()) {
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(width, 800.0))),
                ..Default::default()
            },
            |_| body(),
        );
        out.textures_delta.clear();
    }

    #[test]
    fn account_menu_profile_capsule_returns_to_mobile_profile_tab() {
        let ctx = egui::Context::default();
        let mut app = App::new_headless();
        app.view = AuthView::Main;
        app.route = Route::Chats;
        app.account_menu_open = true;

        // 窄屏：从会话根页打开账号菜单后点「个人资料」，必须真正切到 Profile 根 tab，
        // 而不是只塞一个 right_pane 资料页。长按打开时路由不动，胶囊负责回到 Profile。
        run_with_screen(&ctx, 390.0, || {
            app.open_own_profile_from_account_menu(&ctx);
        });
        assert_eq!(app.route, Route::Profile);
        assert!(app.profile_root_tab);
        assert!(app
            .profile_page
            .as_ref()
            .is_some_and(|page| page.kind == ProfileKind::Own));
        assert!(app.profile_backstack.is_empty());
        assert!(!app.narrow_detail_visible());
        assert!(!app.account_menu_open);

        // 已经在 Profile 根页：再次点胶囊仍停留在 Profile，不压栈、不离开。
        app.account_menu_open = true;
        run_with_screen(&ctx, 390.0, || {
            app.open_own_profile_from_account_menu(&ctx);
        });
        assert_eq!(app.route, Route::Profile);
        assert!(app.profile_backstack.is_empty());
        assert!(!app.account_menu_open);
    }

    #[test]
    fn account_menu_profile_capsule_keeps_desktop_wide_behavior() {
        let ctx = egui::Context::default();
        let mut app = App::new_headless();
        app.view = AuthView::Main;
        app.route = Route::Chats;
        app.account_menu_open = true;

        // 宽屏：仍只打开右栏资料页，不切窄屏底部 tab。
        run_with_screen(&ctx, 1200.0, || {
            app.open_own_profile_from_account_menu(&ctx);
        });
        assert_eq!(app.route, Route::Chats);
        assert!(app.profile_page.is_some());
        assert!(!app.profile_root_tab);
        assert!(!app.account_menu_open);
    }
}
