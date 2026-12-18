//! 窗口壳层组件：左右两栏路由体、内容卡片底色、启动指示器。
//!
//! 左栏 / 右栏只负责面板、背景、边框和路由体的几何；业务动作通过
//! ShellAction 或回调交回 src/app/ui_shell.rs。本模块不访问 App。

use eframe::egui::{self, Color32, CornerRadius, Rect, Ui};

use crate::i18n;
use crate::settings::Settings;
use crate::store::chats::ChatStore;
use crate::store::models::ChatItem;
use crate::store::profile::ProfileData;
use crate::theme;
use crate::ui::components::icons::Icon;
use crate::ui::components::widgets;
use crate::ui::layout::backdrop;
use crate::ui::pages::chat_list;
use crate::ui::pages::contacts;
use crate::ui::pages::profile::{
    self as profile_ui, BotTargetChat, ProfileUiAction, ProfileUiState,
};

/// 路由（UI 侧镜像，业务层的 Route 由 App 映射）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellRoute {
    Chats,
    Contacts,
    Archived,
    Settings,
    Profile,
}

/// 壳层没有需要跨帧保留的 UI 局部状态（滚动/展开都在各自控件里）。
#[derive(Default)]
pub struct ShellUi;

/// 左栏渲染所需的只读快照。
pub struct ShellData {
    pub route: ShellRoute,
    /// 设置页要铺 settings_bg（非设置路由保持卡片底色）。
    pub settings_bg: bool,
}

/// 壳层产生的动作。
#[derive(Debug)]
pub enum ShellAction {
    /// 联系人行点击：打开资料页（数据已在组件内生成）。
    OpenProfile(Box<ProfileData>),
    /// 归档页返回会话列表。
    BackToChats,
    /// 归档列表点击会话（不改变路由）。
    OpenArchivedChat(i64),
    /// 归档列表滚到底，需要补一页。
    LoadMoreArchived,
    /// 资料页回退（返回栈弹一层，栈空回聊天）。
    ProfileBack,
    /// 资料页打开会话：先关资料页、回聊天路由，再打开会话。
    ProfileOpenChat(i64),
    /// 资料页临时提示。
    ProfileNote(String),
    /// 资料页交互动作，交给既有 handle_profile_action。
    Profile(ProfileUiAction),
}

/// 左栏 / 会话列表：面板几何 + 设置页底色，路由体由 App 通过回调绘制。
///`full_width` = 窄窗单栏模式（手机竖屏），列表用满整张内容卡，
/// 不再可拖拽，右侧也不留给消息区。
pub fn left_panel(
    ui: &mut Ui,
    _state: &mut ShellUi,
    data: &ShellData,
    full_width: bool,
    body: &mut dyn FnMut(&mut Ui, ShellRoute),
) {
    let width = ui.available_width();
    // 窄屏单栏没有左右边框：面板内边距也归零，内容真正铺到屏幕两侧。
    let h_gap = if full_width {
        0
    } else {
        crate::ui::COLUMN_GAP as i8
    };
    let panel = egui::Panel::left("left_panel")
        .show_separator_line(false)
        .frame(egui::Frame::new().inner_margin(egui::Margin {
            left: h_gap,
            right: h_gap,
            top: 4,
            bottom: 0,
        }));
    let panel = if full_width {
        panel.resizable(false).exact_size(width)
    } else {
        panel
            .resizable(true)
            // ResizableLayout：侧栏默认 320、可拖 220–400（所有栏目共用）。
            .default_size(320.0)
            .size_range(220.0..=400.0)
    };
    panel.show(ui, |ui| {
        if data.settings_bg {
            // 铺满面板自己的内边距：左栏 frame 留了 4pt 左右 / 4pt 上边距，
            // 只涂内容矩形时四周会露出一圈底层白色卡片，看起来像给设置列表套了个白边。
            // 上/左对齐到内容卡片的左上角，左上圆角跟着卡片走，别把 12pt 圆角盖成直角。
            let r = ui.max_rect();
            let gap = if full_width {
                0.0
            } else {
                crate::ui::COLUMN_GAP
            };
            let r = Rect::from_min_max(
                egui::pos2(r.left() - gap, r.top() - 4.0),
                egui::pos2(r.right() + gap, r.bottom()),
            );
            // Android 透明导航栏贴合屏幕底边：底角跟整张内容卡一样收成直角，
            // 否则圆角缺口会露出一小块白底，看起来仍像底部白边。
            let square_bottom = crate::ui::bottom_safe_inset(ui.ctx(), r.bottom()) > 0.5;
            // 窄窗单栏是一张满宽卡片：左右、顶部都没有圆角边框；宽屏左栏只圆左上，
            // 右下角属于右栏卡片。
            let bottom_radius = if square_bottom { 0 } else { 12 };
            let corners = if full_width {
                CornerRadius {
                    nw: 0,
                    ne: 0,
                    sw: bottom_radius,
                    se: bottom_radius,
                }
            } else {
                CornerRadius {
                    nw: 12,
                    ne: 0,
                    sw: if square_bottom { 0 } else { 4 },
                    se: 0,
                }
            };
            ui.painter().rect_filled(r, corners, theme::settings_bg());
        }
        body(ui, data.route);
    });
}

/// 右栏背景所需的只读快照。
pub struct RightPaneData<'a> {
    pub route: ShellRoute,
    /// 窄窗单栏模式：右栏独占整张内容卡，不画「和左栏相邻」的那条左边框。
    pub standalone: bool,
    /// 壁纸 / 背景规则要读当前设置。
    pub settings: &'a Settings,
    /// 资料页是否覆盖在内容区（决定设置页/资料页的背景规则）。
    pub profile_page: bool,
    /// 群组编辑页是否激活。
    pub group_edit: bool,
    /// 壁纸铺满内容区（整张卡片那层已经画过壁纸，这里不再盖一层）。
    pub fullscreen_backdrop: bool,
    /// 移动端整页滑动时传入未平移的全宽页面矩形。可见裁剪会随滑入逐渐变宽，
    /// 背景若按裁剪后的窄条重算 cover，壁纸会在滑动过程中被瞬时缩放拉伸。
    pub page_rect: Option<Rect>,
}

/// 右栏内容区的路由体类型（App 只负责实际页面，占位页由组件画）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RightPaneContent {
    GroupEdit,
    Profile,
    Chats,
    ArchivedSelected,
    ArchivedEmpty,
    Settings,
    Contacts,
}

/// 画右栏底色与左边框，返回 pane.left()（App 记录给页头遮罩用）。
pub fn right_pane_backdrop(ui: &mut Ui, data: &RightPaneData<'_>) -> f32 {
    // 内容区自己就是一张四角全圆角的卡片：先铺面（比左栏卡片底亮一档），
    // 再把左边框画成贴着这张卡片圆角走的一条线。
    // 必须和卡片裁切矩形求交：available_rect 会一直伸到窗口边（多出右侧/底部
    // 那 4pt 缝），圆角落在裁切区外就会被方形裁掉，右侧上下两个角就看不见了
    let mut pane = ui.available_rect_before_wrap().intersect(ui.clip_rect());
    // Android 竖屏无顶部栏：页面内容从状态栏安全区下沿开始排（App::ui 已留白），
    // 但背景层（纯色 / 默认壁纸 / 图片壁纸）要一直铺到内容卡片顶边、进入状态栏后面，
    // 否则状态栏那一条会露出下层卡片的 content_bg，形成一条色带。
    // 桌面 / 横屏平板 pane.top == card.top，不会触发；内容布局仍用 available_rect，不受影响。
    if let Some(card) = backdrop::content_card(ui.ctx()) {
        if card.top() < pane.top() && card.top() >= ui.clip_rect().top() {
            pane.min.y = card.top();
        }
    }
    // 水平方向用整页宽度，纵向沿用可见的卡片范围：整页滑入时背景不会按可见窄条
    // 重算 cover，同时底部圆角仍跟内容卡片贴合（非 Android 窄窗会留 4pt 底缝）。
    let background = data.page_rect.map_or(pane, |page| {
        Rect::from_min_max(
            egui::pos2(page.left(), pane.top()),
            egui::pos2(page.right(), pane.bottom()),
        )
    });
    let radius = 12.0_f32;
    // Android 透明导航栏贴合屏幕底边：底角跟整张内容卡一样收成直角，
    // 否则圆角缺口会露出白底 / 壁纸缝。
    let square_bottom = crate::ui::bottom_safe_inset(ui.ctx(), pane.bottom()) > 0.5;
    let corners = if data.standalone {
        // 窄窗单栏独占整张满宽卡片：顶部两角没有圆角边框；有底部缝时保留底部圆角。
        let bottom = if square_bottom { 0 } else { radius as u8 };
        CornerRadius {
            nw: 0,
            ne: 0,
            sw: bottom,
            se: bottom,
        }
    } else if square_bottom {
        CornerRadius {
            nw: radius as u8,
            ne: radius as u8,
            sw: 0,
            se: 0,
        }
    } else {
        CornerRadius::same(radius as u8)
    };
    // 壁纸「铺满内容区」时，背景已经在整张卡片那一层画过了，这里不能再盖一层，
    // 否则左栏透出的壁纸会被对话区重新涂成一块纯色。
    // 设置页始终用内容底色：壁纸压在设置卡片下面会明显干扰阅读。
    if data.route == ShellRoute::Settings && !data.profile_page {
        // 壁纸铺满时不能再用 settings_bg 把整块内容区盖掉：那正是「调了全屏/遮罩/
        // 模糊却看不到任何变化」的原因。卡片本身不透明，正文可读性由卡片保证。
        if !data.fullscreen_backdrop {
            ui.painter()
                .rect_filled(pane, corners, theme::settings_bg());
        }
    } else if data.profile_page || data.group_edit {
        // 资料页 / 群组编辑页：全屏壁纸时透明透出整张内容卡片的壁纸；未开启全屏时
        // 必须是详情页底色，不能复用 backdrop::paint（它对图片 / 视频 / 云端壁纸仍会铺图）。
        if !data.fullscreen_backdrop {
            ui.painter()
                .rect_filled(background, corners, theme::detail_bg());
        }
    } else if !data.fullscreen_backdrop {
        // 对话区即使未开启全屏壁纸也仍使用用户选的壁纸（只限制在右栏内）。
        // 背景按整页宽度绘制，避免移动端滑入时 cover 随可见裁剪变形。
        backdrop::paint(ui, background, corners, data.settings);
    }

    if !data.standalone {
        // 卡片左边框：顶部 1/4 圆弧 → 竖直段 → 底部 1/4 圆弧
        let x = pane.left() + 0.5;
        let mut pts: Vec<egui::Pos2> = Vec::with_capacity(24);
        // 从卡片顶边 (x+12, top) 沿圆弧落到左边 (x, top+12)：
        // 若反过来画，圆弧终点在顶边，接下去会拉出一条斜穿整条线的斜线
        for i in 0..=10 {
            let a = 1.5 * std::f32::consts::PI - (i as f32 / 10.0) * std::f32::consts::FRAC_PI_2;
            pts.push(egui::pos2(
                x + radius + radius * a.cos(),
                pane.top() + radius + radius * a.sin(),
            ));
        }
        if square_bottom {
            // 底边贴屏幕边：左边框直落到卡片底边，不画底部圆角。
            pts.push(egui::pos2(x, pane.bottom()));
        } else {
            pts.push(egui::pos2(x, pane.bottom() - radius));
            for i in 0..=10 {
                let a = std::f32::consts::PI - (i as f32 / 10.0) * std::f32::consts::FRAC_PI_2;
                pts.push(egui::pos2(
                    x + radius + radius * a.cos(),
                    pane.bottom() - radius + radius * a.sin(),
                ));
            }
        }
        ui.painter().add(egui::Shape::line(
            pts,
            egui::Stroke::new(1.0, theme::pane_divider()),
        ));
    }

    pane.left()
}

/// 右栏内容区：CentralPanel 壳 + 占位页；实际页面由 App 回调绘制。
pub fn right_pane_content(
    ui: &mut Ui,
    _state: &mut ShellUi,
    content: RightPaneContent,
    body: &mut dyn FnMut(&mut Ui),
) {
    egui::CentralPanel::default()
        // 内容区已经自己铺好圆角面，面板本身不要再上色/加内边距
        .frame(egui::Frame::new())
        .show(ui, |ui| match content {
            RightPaneContent::ArchivedEmpty => {
                widgets::placeholder(
                    ui,
                    Icon::Archive,
                    &i18n::tr("FilterArchived", "已归档"),
                    "选择一个归档会话查看消息",
                );
            }
            RightPaneContent::Contacts => {
                contacts::contact_details_placeholder(ui);
            }
            _ => body(ui),
        });
}

/// 资料页体：绘制整页并输出动作。
///
/// has_discussion 由 App 从 supergroupFullInfo 投影，避免页面自己查业务缓存。
pub fn profile_body(
    ui: &mut Ui,
    data: &ProfileData,
    tab: &mut usize,
    settings: &Settings,
    state: &mut ProfileUiState,
    has_discussion: bool,
    // 机器人添加器的候选对话（App 过滤后的快照；空 = 没有可添加的目标）。
    bot_targets: &[BotTargetChat],
) -> Vec<ShellAction> {
    let mut actions = Vec::new();
    // 「查看讨论」只在频道真有讨论组时出现（linked_chat_id 来自 supergroupFullInfo）。
    state.has_discussion = has_discussion;
    let outcome = profile_ui::profile_page_with_state(ui, data, tab, settings, state, bot_targets);
    for action in outcome.actions {
        actions.push(ShellAction::Profile(action));
    }
    if outcome.back {
        actions.push(ShellAction::ProfileBack);
    }
    if let Some(chat_id) = outcome.open_chat {
        actions.push(ShellAction::ProfileOpenChat(chat_id));
    }
    if let Some(note) = outcome.note {
        actions.push(ShellAction::ProfileNote(note));
    }
    actions
}

/// 归档左栏数据。
pub struct ArchivedData<'a> {
    pub mock: bool,
    pub archived_chats: &'a [ChatItem],
    pub chats: &'a ChatStore,
    /// 已缓存的归档会话 id（App 按 ChatStore 版本维护）。
    pub ids: &'a [i64],
    pub selected_chat: Option<i64>,
    pub settings: &'a Settings,
    /// 业务上是否还允许补页（App 已判定未到底 / 未达页数上限 / 没有在飞请求）。
    pub can_load_more: bool,
}

pub fn archived_body(ui: &mut Ui, data: &ArchivedData<'_>) -> Vec<ShellAction> {
    let mut actions = Vec::new();
    if widgets::back_title(ui, &i18n::tr("ArchivedChats", "已归档的聊天")) {
        actions.push(ShellAction::BackToChats);
        return actions;
    }
    ui.add_space(2.0);
    // 归档页同样虚拟化：先按 ChatStore 版本缓存归档 id，渲染时只画视口内的行。
    let ids = data.ids;
    let mut open = None;
    let mut list_ui = crate::ui::scroll_ui_to_split(ui);
    let scroll_salt = "archived_scroll";
    crate::ui::components::touch_scroll::prepare(&list_ui, scroll_salt);
    let out = crate::ui::components::touch_scroll::vertical(scroll_salt)
        .auto_shrink([false, false])
        .show(&mut list_ui, |ui| {
            crate::ui::keep_content_width(ui);
            if ids.is_empty() {
                chat_list::empty_hint(ui, "没有归档的会话");
                return;
            }
            const TOP_PAD: f32 = 2.0;
            const OVERSCAN: f32 = chat_list::ROW_H * 2.0;
            let content_top = ui.cursor().min.y;
            let clip = ui.clip_rect();
            let visible_top = clip.min.y - content_top;
            let visible_bottom = clip.max.y - content_top;
            ui.add_space(TOP_PAD);
            let rows = ids.len();
            let first = if visible_top + OVERSCAN > TOP_PAD {
                (((visible_top - OVERSCAN - TOP_PAD) / chat_list::ROW_H)
                    .floor()
                    .max(0.0) as usize)
                    .min(rows)
            } else {
                0
            };
            if first > 0 {
                ui.add_space(first as f32 * chat_list::ROW_H);
            }
            let visible_rows = (((visible_bottom - visible_top + OVERSCAN * 2.0) / chat_list::ROW_H)
                .ceil()
                .max(0.0) as usize)
                + 1;
            let last = (first + visible_rows).min(rows);
            for index in first..last {
                let id = ids[index];
                let item = if data.mock {
                    data.archived_chats.iter().find(|item| item.id == id)
                } else {
                    data.chats.get(id)
                };
                let Some(item) = item else {
                    continue;
                };
                let selected = data.selected_chat == Some(item.id);
                // 归档也是独立 chat list：行上的图钉取归档位置的置顶。
                if chat_list::chat_row(ui, item, selected, item.pinned, data.settings).clicked() {
                    open = Some(item.id);
                }
            }
            let rest = rows.saturating_sub(last);
            if rest > 0 {
                ui.add_space(rest as f32 * chat_list::ROW_H);
            }
            // 透明导航栏下内容铺到屏幕底边：末尾给手势条留出滚动余量。
            ui.add_space(crate::ui::bottom_scroll_pad(ui));
        });
    let scroll_y = out.state.clamped_offset().y;
    let max_scroll = (out.content_size.y - out.inner_rect.height()).max(0.0);
    // 归档列表同样按需补页（归档是独立 ChatList，进页面后自行分页）。
    if data.can_load_more && (max_scroll <= 0.0 || scroll_y >= max_scroll - chat_list::ROW_H * 3.0)
    {
        actions.push(ShellAction::LoadMoreArchived);
    }
    if let Some(id) = open {
        actions.push(ShellAction::OpenArchivedChat(id));
    }
    actions
}

/// 整窗玻璃底层数据。
pub struct WindowChromeData {
    /// 云母材质由 DWM 直接铺满整窗，不再叠半透明玻璃层——叠了就成了灰层，不是云母。
    pub mica: bool,
    /// 亚克力模式铺 chrome_glass，否则退回侧栏底色。
    pub acrylic: bool,
    /// 非亚克力时的兜底底色（App 从当前 Theme 实例取）。
    pub sidebar_bg: Color32,
}

/// 整窗玻璃底层：顶栏、侧栏都透出它（绝对定位玻璃层）。
pub fn paint_window_chrome(ui: &Ui, data: &WindowChromeData) {
    if data.mica {
        return;
    }
    let chrome = if data.acrylic {
        theme::chrome_glass()
    } else {
        data.sidebar_bg
    };
    ui.painter().rect_filled(ui.max_rect(), 0.0, chrome);
}

/// 内容区圆角卡片底色（壁纸铺满时改由 backdrop 画，避免底白和媒体 AA 边混色）。
pub fn paint_content_card(
    ui: &Ui,
    card: Rect,
    corners: CornerRadius,
    settings: &Settings,
    content_bg: Color32,
    wallpaper_on_card: bool,
) {
    if wallpaper_on_card {
        // bleed 0：这张卡片下面直接是窗口透明层（没有白底可藏），
        // 媒体外扩的 1pt 会压在卡片圆角外侧，沿边多一条深色描边。
        backdrop::paint_with_bleed(ui, card, corners, settings, 0.0);
    } else {
        ui.painter().rect_filled(card, corners, content_bg);
    }
}

/// 启动加载指示器（统一 spinner，0.7s 后消失）。
pub fn startup_spinner(ui: &Ui) {
    let center = ui.max_rect().center();
    widgets::spinner_at(ui, Rect::from_center_size(center, egui::vec2(36.0, 36.0)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_left(full_width: bool) -> (f32, Rect) {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let mut state = ShellUi::default();
        let data = ShellData {
            route: ShellRoute::Chats,
            settings_bg: false,
        };
        let mut remaining = 0.0;
        let mut inner_rect = Rect::NOTHING;
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 600.0),
                )),
                ..Default::default()
            },
            |ui| {
                left_panel(ui, &mut state, &data, full_width, &mut |inner, _| {
                    inner_rect = inner.max_rect();
                });
                remaining = ui.available_width();
            },
        );
        out.textures_delta.clear();
        (remaining, inner_rect)
    }

    #[test]
    fn narrow_left_panel_uses_the_whole_card_and_wide_panel_does_not() {
        let (narrow, narrow_inner) = run_left(true);
        assert!(narrow < 1.0, "窄窗列表应占满整宽，剩余 {narrow}");
        // 回归（问题 3）：不仅面板占满，面板 frame 的左右内边距也必须为 0，
        // 否则列表内容仍会在屏幕两侧留下 4pt 边框。
        assert_eq!(narrow_inner.left(), 0.0, "窄屏左边不应有内边距");
        assert_eq!(narrow_inner.right(), 600.0, "窄屏右边不应有内边距");
        let (wide, wide_inner) = run_left(false);
        assert!(wide > 200.0, "两栏模式仍给右栏留出宽度，剩余 {wide}");
        assert_eq!(
            wide_inner.left(),
            crate::ui::COLUMN_GAP,
            "宽屏保留分栏内边距"
        );
    }

    /// 模拟移动端整页滑入：第 1 页从右侧偏移 120pt 进入，屏幕只露出左侧 280pt。
    fn run_right(
        route: ShellRoute,
        profile_page: bool,
        fullscreen_backdrop: bool,
        wallpaper: crate::settings::Wallpaper,
    ) -> egui::FullOutput {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let clip = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(400.0, 800.0));
        let page = clip.translate(egui::vec2(120.0, 0.0));
        let mut settings = Settings::default();
        settings.wallpaper = wallpaper;
        settings.wallpaper_fullscreen = fullscreen_backdrop;
        let data = RightPaneData {
            route,
            standalone: true,
            settings: &settings,
            profile_page,
            group_edit: false,
            fullscreen_backdrop,
            page_rect: Some(page),
        };
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(clip),
                ..Default::default()
            },
            |ui| {
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(page)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                child.set_clip_rect(clip);
                right_pane_backdrop(&mut child, &data);
            },
        );
        output.textures_delta.clear();
        output
    }

    #[test]
    fn profile_without_fullscreen_uses_detail_bg() {
        let output = run_right(
            ShellRoute::Profile,
            true,
            false,
            crate::settings::Wallpaper::GradientBlue,
        );
        let expected = Rect::from_min_max(egui::pos2(120.0, 0.0), egui::pos2(520.0, 800.0));
        let background = output.shapes.iter().find_map(|clipped| {
            let egui::Shape::Rect(rect) = &clipped.shape else {
                return None;
            };
            (rect.rect == expected).then_some(rect)
        });
        let background = background.expect("资料页必须铺一层完整宽度的详情底色");
        assert_eq!(background.fill, theme::detail_bg());
        assert!(
            background.brush.is_none(),
            "未开启全屏壁纸时资料页不能把壁纸贴图铺回来"
        );
    }

    #[test]
    fn profile_with_fullscreen_wallpaper_does_not_cover_root_backdrop() {
        let output = run_right(
            ShellRoute::Profile,
            true,
            true,
            crate::settings::Wallpaper::GradientBlue,
        );
        assert!(
            !output.shapes.iter().any(
                |clipped| matches!(&clipped.shape, egui::Shape::Rect(rect) if rect.brush.is_some())
            ),
            "全屏壁纸已经由整张内容卡片绘制，右栏不能再盖一层背景"
        );
    }

    #[test]
    fn slided_chat_background_uses_full_page_width() {
        let output = run_right(
            ShellRoute::Chats,
            false,
            false,
            crate::settings::Wallpaper::GradientBlue,
        );
        // 页面真实宽度 400（偏移后 120..520），不能按屏幕内的 280 窄条重算 cover。
        let expected = Rect::from_min_max(egui::pos2(120.0, 0.0), egui::pos2(520.0, 800.0));
        assert!(
            output.shapes.iter().any(|clipped| {
                matches!(&clipped.shape, egui::Shape::Rect(rect) if rect.rect == expected && rect.brush.is_some())
            }),
            "滑动页的壁纸背景必须保持整页宽度，不能随可见裁剪逐帧重排"
        );
    }
}
