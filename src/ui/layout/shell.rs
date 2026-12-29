//! 窗口壳层组件：左右两栏路由体、内容卡片底色、启动指示器。
//!
//! 左栏 / 右栏只负责面板、背景、边框和路由体的几何；业务动作通过
//! ShellAction 或回调交回 src/app/ui_shell.rs。本模块不访问 App。

use eframe::egui::{self, Color32, CornerRadius, Rect, Ui};

use crate::i18n;
use crate::settings::Settings;
use crate::store::chat_background::ChatBackgroundView;
use crate::store::chats::ChatStore;
use crate::store::models::ChatItem;
use crate::store::profile::ProfileData;
use crate::theme;
use crate::ui::components::chat_background as bg_paint;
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
    /// 当前会话的自定义背景（`chat.background`）；None = 未设置，沿用全局壁纸。
    /// 只铺对话区（右栏），不铺整张内容卡片——全屏壁纸仍由全局设置决定。
    pub chat_background: Option<&'a ChatBackgroundView>,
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

impl RightPaneData<'_> {
    /// 这一页是否绘制自己的不透明背景（设置页底色、资料页 / 群组编辑底色、
    /// 会话自定义壁纸）。这类背景属于页面本身，转场时随页面一起移动；
    /// 其余页面共用全局壁纸，壁纸固定在根层，只移动上层 UI。
    pub fn has_own_background(&self) -> bool {
        if self.route == ShellRoute::Settings && !self.profile_page {
            !self.fullscreen_backdrop
        } else if self.profile_page || self.group_edit {
            !self.fullscreen_backdrop
        } else {
            self.chat_background.is_some()
        }
    }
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
pub fn right_pane_backdrop(ui: &mut Ui, data: &RightPaneData<'_>, paint_background: bool) -> f32 {
    let PaneGeometry { pane, .. } = pane_geometry(ui, data);
    if paint_background {
        right_pane_background(ui, data);
        right_pane_border(ui, data);
    }
    pane.left()
}

/// 画右栏背景：设置页 / 资料页 / 群组编辑的页面底色、会话自定义壁纸，或共用的全局壁纸。
pub fn right_pane_background(ui: &mut Ui, data: &RightPaneData<'_>) {
    let PaneGeometry {
        pane,
        background,
        corners,
    } = pane_geometry(ui, data);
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
            let page_bg = if data.group_edit {
                theme::settings_bg()
            } else {
                theme::detail_bg()
            };
            ui.painter().rect_filled(background, corners, page_bg);
        }
    } else if let Some(chat_background) = data.chat_background {
        // 会话自定义壁纸只在对话区生效：放在全局壁纸（含开启全屏时铺满整张卡片的
        // 全局壁纸）之上，只覆盖右栏；左栏与其它页面保持全局全屏壁纸。
        // 会话壁纸的强度 / 深色压暗来自 TDLib 背景自身，不叠加全局「遮罩」。
        let texture = match &chat_background.kind {
            crate::store::chat_background::BackgroundKind::Pattern { .. } => None,
            _ => bg_paint::document_texture(ui, chat_background),
        };
        bg_paint::paint(
            ui,
            background,
            corners,
            chat_background,
            theme::is_dark(),
            texture.as_ref(),
        );
    } else if !data.fullscreen_backdrop {
        // 对话区即使未开启全屏壁纸也仍使用用户选的壁纸（只限制在右栏内）。
        // 背景按整页宽度绘制，避免移动端滑入时 cover 随可见裁剪变形。
        backdrop::paint(ui, background, corners, data.settings);
    }
}

/// 画右栏卡片左边框（两栏布局；窄窗单栏 standalone 不画），返回 pane.left()。
pub fn right_pane_border(ui: &mut Ui, data: &RightPaneData<'_>) -> f32 {
    let PaneGeometry { pane, .. } = pane_geometry(ui, data);
    if !data.standalone {
        let radius = 12.0_f32;
        let square_bottom = crate::ui::bottom_safe_inset(ui.ctx(), pane.bottom()) > 0.5;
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

struct PaneGeometry {
    pane: Rect,
    background: Rect,
    corners: CornerRadius,
}

fn pane_geometry(ui: &Ui, data: &RightPaneData<'_>) -> PaneGeometry {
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
    PaneGeometry {
        pane,
        background,
        corners,
    }
}

/// 只铺共用的全局壁纸（没有独立背景的右栏页面）。转场回放帧里壁纸不进快照，
/// 由根层每帧重绘，动画期间保持不动。
pub fn paint_shared_wallpaper(ui: &mut Ui, data: &RightPaneData<'_>) {
    if data.fullscreen_backdrop {
        // 全屏壁纸铺在整张卡片上，每帧已经重绘过。
        return;
    }
    let PaneGeometry {
        background,
        corners,
        ..
    } = pane_geometry(ui, data);
    backdrop::paint(ui, background, corners, data.settings);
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
                    &i18n::tr("FilterArchived", "FilterArchived"),
                    "own.overlays.select_an_archived_chat_to_view_its_messages",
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
    if widgets::back_title(ui, &i18n::tr("ArchivedChats", "ArchivedChats")) {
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
