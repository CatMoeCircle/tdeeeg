//! 陌生人会话的顶部账号信息卡与「添加联系人 / 屏蔽用户」操作栏。
//!
//! 对齐 Unigram `ChatAccountInfo` / `ChatActionBarView` 的文案与数据口径：
//! - 操作栏是顶部统一玻璃卡的一行（与置顶 / 翻译同栈，置于置顶之前），
//!   按钮顺序按 Telegram Android 截图：添加联系人（品牌色）→ 屏蔽用户（危险色）→ 关闭；
//! - 账号信息卡显示昵称（只有名称，不带 @username，与 Unigram `user.FullName()` 一致）、
//!   联系人状态、电话国家（国旗 + 国家名）、注册年月、
//!   「非官方账号 / 认证说明」；不画假按钮（Unigram 的卡片本身也只读）。
//!
//! 本模块只负责绘制与产出 [StrangerAction]；权限判定与 TDLib 请求在 App 层。

use eframe::egui::{self, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Ui, Vec2};

use crate::i18n;
use crate::store::models::{AccountInfoView, ChatActionBarInfo, UserInfo};
use crate::theme;
use crate::ui::components::icons::{self, Icon};

/// 操作栏高：Unigram `ChatActionBarView` 的 32；本端顶部置顶 / 翻译栏是 36，
/// 操作栏沿用 32 以保持 Unigram 的层级，不借置顶栏的 36。
const BAR_H: f32 = 32.0;
/// 左右内距（页头 / 置顶同一条视觉边线）。
const BAR_PAD_X: f32 = 12.0;
/// 关闭按钮热区 48×32（Unigram 固定 48 宽）；这里取 36 宽以保证桌面点击轻松。
const CLOSE_SIDE: f32 = 36.0;

/// 操作栏按钮动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrangerAction {
    AddContact,
    Block,
    Unarchive,
    Dismiss,
}

/// 能画出来的按钮（单一判定在 App 层的 `stranger_view_data`）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StrangerActions {
    pub add_contact: bool,
    pub block: bool,
    pub unarchive: bool,
}

/// 顶部账号信息卡的数据（由 App 从 `chat.action_bar.account_info` + users 表装配）。
#[derive(Debug, Clone, Default)]
pub struct StrangerAccountData {
    pub title: String,
    pub is_contact: bool,
    /// ISO 国家码对应的国旗 emoji；为空时这一行不画。
    pub country_flag: String,
    pub country_name: String,
    pub registration_year: i32,
    pub registration_month: i32,
    /// None = `ContactInfoNotVerified`（非官方账号）；Some = 认证说明文本。
    pub verification_text: Option<String>,
    /// 卡片下方两条「用户已更新照片 / 名称」服务胶囊（仅对应日期非 0 时存在）。
    pub notices: Vec<String>,
    /// `userFullInfo.group_in_common_count`；>0 时显示 `ContactInfoCommonGroups` 行。
    pub common_groups: i32,
}

/// 陌生人区的一帧只读快照：操作栏与账号信息卡可独立出现。
#[derive(Debug, Clone, Default)]
pub struct StrangerViewData {
    pub actions: Option<StrangerActions>,
    pub account: Option<StrangerAccountData>,
}

/// 操作栏按钮的单一判定（UI 只按结果渲染，动作分发端再判一次，见 V1）。
///
/// - `AddContact`：非联系人、非 bot / 支持账号 / 已注销时可添加；
/// - `ReportAddBlock`：`can_unarchive` 时不给「添加联系人」（Unigram 是取消归档 + 屏蔽）；
///   未屏蔽时可「屏蔽用户」；
/// - 其余 TDLib 分支本端暂不出本操作栏。
pub fn actions_for(
    action_bar: &ChatActionBarInfo,
    user: Option<&UserInfo>,
    has_user_id: bool,
    blocked: bool,
) -> Option<StrangerActions> {
    if !has_user_id {
        return None;
    }
    match action_bar {
        ChatActionBarInfo::AddContact => {
            let can_add = user.is_none_or(|user| {
                !user.is_contact && !user.is_bot && !user.is_support && !user.deleted
            });
            can_add.then_some(StrangerActions {
                add_contact: true,
                block: false,
                unarchive: false,
            })
        }
        ChatActionBarInfo::ReportAddBlock { can_unarchive, .. } => {
            let can_add = !*can_unarchive
                && user.is_none_or(|user| {
                    !user.is_contact && !user.is_bot && !user.is_support && !user.deleted
                });
            let can_block = !blocked && user.is_none_or(|user| !user.is_bot && !user.deleted);
            (can_add || can_block || *can_unarchive).then_some(StrangerActions {
                add_contact: can_add,
                block: can_block,
                unarchive: *can_unarchive,
            })
        }
        ChatActionBarInfo::None | ChatActionBarInfo::Other => None,
    }
}

/// 顶部账号信息卡的单一判定：`chatActionBarReportAddBlock.account_info` 非空，
/// 且不是 bot / 已注销账号（Unigram `DialogViewModel.AddHeaderAsync` 同口径）。
pub fn account_for<'a>(
    action_bar: &'a ChatActionBarInfo,
    user: Option<&UserInfo>,
) -> Option<&'a AccountInfoView> {
    let ChatActionBarInfo::ReportAddBlock {
        account_info: Some(info),
        ..
    } = action_bar
    else {
        return None;
    };
    let bot_or_deleted = user.is_some_and(|user| user.is_bot || user.deleted);
    (!bot_or_deleted).then_some(info)
}

/// 操作栏（bare 形态，底色 / 圆角由宿主顶部统一玻璃卡提供）。
pub fn action_bar(ui: &mut Ui, actions: &StrangerActions) -> Option<StrangerAction> {
    if !actions.add_contact && !actions.block && !actions.unarchive {
        return None;
    }
    let width = ui.available_width().max(1.0);
    let (bar, _) = ui.allocate_exact_size(egui::vec2(width, BAR_H), Sense::hover());
    let mut clicked = None;

    let close_rect = Rect::from_center_size(
        Pos2::new(bar.right() - BAR_PAD_X - CLOSE_SIDE * 0.5, bar.center().y),
        Vec2::new(CLOSE_SIDE, BAR_H),
    );
    let close = ui.interact(
        close_rect,
        ui.scope_id().with("stranger_action_close"),
        Sense::click(),
    );
    if close.hovered() {
        ui.painter().rect_filled(
            close_rect.shrink(2.0),
            CornerRadius::same(8),
            theme::hover_bg(),
        );
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    icons::paint(
        ui,
        Icon::Close,
        Rect::from_center_size(close_rect.center(), Vec2::splat(16.0)),
        if close.hovered() {
            theme::text_primary()
        } else {
            theme::text_faint()
        },
    );
    let close = close.on_hover_text(i18n::tr("Close", "关闭"));
    if close.clicked() {
        clicked = Some(StrangerAction::Dismiss);
    }

    // 截图顺序：左「添加联系人」（品牌色）→ 右「屏蔽用户」（危险色）→ 关闭。
    let mut slots: Vec<(StrangerAction, String, Color32)> = Vec::with_capacity(3);
    if actions.unarchive {
        slots.push((
            StrangerAction::Unarchive,
            i18n::tr("Unarchive", "取消归档"),
            theme::brand(),
        ));
    }
    if actions.add_contact {
        slots.push((
            StrangerAction::AddContact,
            i18n::tr("AddContactChat", "添加联系人"),
            theme::brand(),
        ));
    }
    if actions.block {
        slots.push((
            StrangerAction::Block,
            i18n::tr("ReportSpamUser", "屏蔽用户"),
            theme::error(),
        ));
    }
    let left = bar.left() + BAR_PAD_X;
    let right = close_rect.left() - 4.0;
    let count = slots.len() as f32;
    let gap = 4.0;
    let slot_w = ((right - left) - gap * (count - 1.0)).max(1.0) / count;
    for (index, (action, label, color)) in slots.into_iter().enumerate() {
        let rect = Rect::from_min_size(
            Pos2::new(left + index as f32 * (slot_w + gap), bar.top()),
            Vec2::new(slot_w, BAR_H),
        );
        let response = ui.interact(
            rect,
            ui.scope_id().with(("stranger_action", index)),
            Sense::click(),
        );
        if response.hovered() {
            ui.painter().rect_filled(
                rect.shrink2(Vec2::new(2.0, 2.0)),
                CornerRadius::same(8),
                theme::hover_bg(),
            );
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let galley = ui
            .painter()
            .layout_no_wrap(label, FontId::proportional(13.0), color);
        let pos = Pos2::new(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        );
        // egui 没有真实 SemiBold 字重：与 service 实体一致，再叠 0.3pt 近似加粗。
        ui.painter().galley(pos, galley.clone(), color);
        ui.painter()
            .galley(pos + Vec2::new(0.3, 0.0), galley, color);
        if response.clicked() {
            clicked = Some(action);
        }
    }
    clicked
}

/// 账号信息卡的排版度量：量高与绘制共用同一份布局，避免滚动锚点与实际高度漂移。
struct AccountCardLayout {
    card_w: f32,
    card_h: f32,
    block_h: f32,
    inner_w: f32,
    title_g: std::sync::Arc<egui::Galley>,
    status_g: std::sync::Arc<egui::Galley>,
    footer_g: std::sync::Arc<egui::Galley>,
    label_gs: Vec<std::sync::Arc<egui::Galley>>,
    value_gs: Vec<std::sync::Arc<egui::Galley>>,
    notice_galleys: Vec<std::sync::Arc<egui::Galley>>,
    notice_heights: Vec<f32>,
    label_w: f32,
    value_w: f32,
    row_h: f32,
    gap_status: f32,
    gap_rows: f32,
    verified: bool,
}

fn account_layout(ui: &Ui, data: &StrangerAccountData, outer_w: f32) -> AccountCardLayout {
    // 标题只有名称（Unigram `ChatAccountInfo.Title = user.FullName()`），不拼 @username。
    let title = data.title.clone();
    let status = if data.is_contact {
        i18n::tr("ContactInfoIsContact", "联系人")
    } else {
        i18n::tr("ContactInfoIsNotContact", "非联系人")
    };
    let label_color = theme::text_muted();
    let value_color = theme::text_primary();
    let muted = theme::text_muted();

    // 两列信息行：电话行只显示国旗 + 国家名（不是号码）；注册年月 0 时隐藏。
    let mut rows: Vec<(String, String)> = Vec::new();
    let country = data.country_name.trim();
    let flag = data.country_flag.trim();
    if !country.is_empty() || !flag.is_empty() {
        let value = match (flag.is_empty(), country.is_empty()) {
            (false, false) => format!("{flag} {country}"),
            (false, true) => flag.to_owned(),
            _ => country.to_owned(),
        };
        rows.push((i18n::tr("ContactInfoPhone", "电话号码"), value));
    }
    let month_year = month_year(data.registration_year, data.registration_month);
    if !month_year.is_empty() {
        rows.push((i18n::tr("ContactInfoRegistration", "注册于"), month_year));
    }
    if data.common_groups > 0 {
        rows.push((
            i18n::tr("ContactInfoCommonGroups", "共同群组"),
            i18n::tr_declension("Groups", "{0} 个群组", i64::from(data.common_groups)),
        ));
    }

    // 文本样式对齐 Unigram：Title 16 / Subtitle 16，Status 与信息行正文 13 左右，
    // 底部认证行 Caption 12；`text_primary` 作白字、`text_muted` 作 0xBB 次的灰白字。
    let title_size = 16.0_f32;
    let status_size = 14.0_f32;
    let row_size = 13.0_f32;
    let footer_size = 12.0_f32;
    let pad_x = 12.0_f32;
    let pad_y = 10.0_f32;
    let max_content_w = 480.0_f32 - pad_x * 2.0;
    let measure = |text: &String, size: f32, color: eframe::egui::Color32| {
        ui.painter()
            .layout_no_wrap(text.clone(), FontId::proportional(size), color)
    };
    let title_g = ui.painter().layout(
        title,
        FontId::proportional(title_size),
        value_color,
        max_content_w,
    );
    let status_g = ui
        .painter()
        .layout_no_wrap(status, FontId::proportional(status_size), muted);
    let label_gs: Vec<_> = rows
        .iter()
        .map(|(label, _)| measure(label, row_size, label_color))
        .collect();
    let value_gs: Vec<_> = rows
        .iter()
        .map(|(_, value)| measure(value, row_size, value_color))
        .collect();
    let label_w = label_gs.iter().map(|g| g.size().x).fold(0.0_f32, f32::max);
    let value_w = value_gs.iter().map(|g| g.size().x).fold(0.0_f32, f32::max);
    let row_h = (row_size * 1.45).max(18.0);
    let footer = data
        .verification_text
        .clone()
        .filter(|text| !text.trim().is_empty());
    let verified = footer.is_some();
    let footer_text = footer.unwrap_or_else(|| i18n::tr("ContactInfoNotVerified", "非官方账号"));
    let footer_g = ui.painter().layout(
        footer_text,
        FontId::proportional(footer_size),
        muted,
        max_content_w,
    );
    let footer_icon = 16.0_f32;
    let footer_gap = 5.0_f32;
    let footer_row_w = (footer_icon + footer_gap + footer_g.size().x).min(max_content_w);

    // 自然宽度（Unigram：MinWidth=216 含左右 padding；内容过宽时按 480 上限换行）。
    let row_block_w = label_w + 8.0 + value_w;
    let content_w = title_g
        .size()
        .x
        .max(status_g.size().x)
        .max(row_block_w)
        .max(footer_row_w)
        .min(max_content_w);
    let card_w = (content_w + pad_x * 2.0).max(216.0).min(480.0);
    let inner_w = (card_w - pad_x * 2.0).max(60.0);
    let rows_h = row_h * rows.len() as f32;
    let gap_status = 8.0_f32;
    let gap_rows = if rows.is_empty() { 0.0 } else { 8.0 };
    let card_h = pad_y
        + title_g.size().y
        + 2.0
        + status_g.size().y
        + gap_status
        + rows_h
        + gap_rows
        + footer_g
            .size()
            .y
            .max(if verified { 0.0 } else { footer_icon })
        + pad_y;

    let outer_w = outer_w.max(1.0);
    let notices = data.notices.iter().filter(|text| !text.trim().is_empty());
    let notice_galleys: Vec<_> = notices
        .map(|text| {
            ui.painter().layout(
                text.clone(),
                FontId::proportional(12.0),
                muted,
                (outer_w - 48.0).clamp(120.0, 456.0),
            )
        })
        .collect();
    let notice_gap = 4.0_f32;
    let notice_heights: Vec<f32> = notice_galleys.iter().map(|g| g.size().y + 8.0).collect();
    let notices_h: f32 = notice_heights.iter().sum::<f32>()
        + notice_gap * notice_heights.len().saturating_sub(1) as f32;
    let block_h = 4.0
        + card_h
        + if notices_h > 0.0 {
            4.0 + notices_h
        } else {
            0.0
        }
        + 4.0;

    AccountCardLayout {
        card_w,
        card_h,
        block_h,
        inner_w,
        title_g,
        status_g,
        footer_g,
        label_gs,
        value_gs,
        notice_galleys,
        notice_heights,
        label_w,
        value_w,
        row_h,
        gap_status,
        gap_rows,
        verified,
    }
}

/// 只量整块高度（滚动内容的前缀占位 / `rows.prepare` 的 `prefix_inset` 用）。
pub fn account_height(ui: &Ui, data: &StrangerAccountData, outer_w: f32) -> f32 {
    account_layout(ui, data, outer_w).block_h
}

/// 顶部账号信息卡：头像是消息区顶部内容的一部分（会随消息列表滚走，不是固定在页头的浮层）。
///
/// 版式按 Unigram `ChatAccountInfo.xaml`：居中自然宽度卡片（216–480）+ 底部两条更新
/// 照片 / 名称胶囊。返回整块矩形；`outer_w` 由滚动容器传入，量高与绘制用同一宽度。
pub fn account_card(ui: &mut Ui, data: &StrangerAccountData, outer_w: f32) -> Rect {
    let layout = account_layout(ui, data, outer_w);
    let outer_w = outer_w.max(1.0);
    let label_color = theme::text_muted();
    let value_color = theme::text_primary();
    let muted = theme::text_muted();
    let footer_icon = 16.0_f32;
    let footer_gap = 5.0_f32;
    let notice_gap = 4.0_f32;

    // 手工分配整块并直接 painter 绘制：宽度严格居中、不依赖嵌套 Ui 的可用宽度。
    let (slot, _) = ui.allocate_exact_size(Vec2::new(outer_w, layout.block_h), Sense::hover());
    let cx = slot.center().x;
    let card_rect = Rect::from_min_size(
        Pos2::new(cx - layout.card_w * 0.5, slot.top() + 4.0),
        Vec2::new(layout.card_w, layout.card_h),
    );
    let painter = ui.painter().clone();
    painter.rect_filled(card_rect, CornerRadius::same(16), theme::notice_surface());
    let mut y = card_rect.top() + 10.0;

    let title_pos = Pos2::new(cx - layout.title_g.size().x * 0.5, y);
    painter.galley(
        title_pos + Vec2::new(0.35, 0.0),
        layout.title_g.clone(),
        value_color,
    );
    painter.galley(title_pos, layout.title_g.clone(), value_color);
    y += layout.title_g.size().y + 2.0;

    painter.galley(
        Pos2::new(cx - layout.status_g.size().x * 0.5, y),
        layout.status_g.clone(),
        muted,
    );
    y += layout.status_g.size().y + layout.gap_status;

    if !layout.label_gs.is_empty() {
        let gap = 8.0_f32;
        let row_w = (layout.label_w + gap + layout.value_w).min(layout.inner_w);
        let start_x = cx - row_w * 0.5;
        for (index, label_g) in layout.label_gs.iter().enumerate() {
            let value_g = &layout.value_gs[index];
            let label_y = y + (layout.row_h - label_g.size().y).max(0.0) * 0.5;
            painter.galley(
                Pos2::new(start_x + layout.label_w - label_g.size().x, label_y),
                label_g.clone(),
                label_color,
            );
            let value_y = y + (layout.row_h - value_g.size().y).max(0.0) * 0.5;
            painter.galley(
                Pos2::new(start_x + layout.label_w + gap, value_y),
                value_g.clone(),
                value_color,
            );
            y += layout.row_h;
        }
        y += layout.gap_rows;
    }

    // 底部认证行：非官方账号（Android 截图）带圆形提示图标；认证说明用 BadgeCheck
    // （Unigram 是认证 bot 的自定义 emoji，本端暂不解析该纹理，用同义图标兜底）。
    let footer_h = layout.footer_g.size().y.max(footer_icon);
    let icon_w = footer_icon + footer_gap;
    let row_w = (icon_w + layout.footer_g.size().x).min(layout.inner_w);
    let footer_start = cx - row_w * 0.5;
    icons::paint(
        ui,
        if layout.verified {
            Icon::BadgeCheck
        } else {
            Icon::Info
        },
        Rect::from_center_size(
            Pos2::new(footer_start + footer_icon * 0.5, y + footer_h * 0.5),
            Vec2::splat(15.0),
        ),
        muted,
    );
    let text_x = footer_start + icon_w;
    painter.galley(
        Pos2::new(
            text_x,
            y + (footer_h - layout.footer_g.size().y).max(0.0) * 0.5,
        ),
        layout.footer_g.clone(),
        muted,
    );

    // 卡片下方：更新头像 / 更新名称两条服务胶囊（PhotoInfo → FullNameInfo，与截图顺序一致）。
    let mut ny = card_rect.bottom() + 4.0;
    for (index, galley) in layout.notice_galleys.iter().enumerate() {
        let pill_w = (galley.size().x + 24.0).min(outer_w).max(1.0);
        let pill_h = galley.size().y + 8.0;
        let pill = Rect::from_min_size(Pos2::new(cx - pill_w * 0.5, ny), Vec2::new(pill_w, pill_h));
        painter.rect_filled(pill, CornerRadius::same(255), theme::notice_surface());
        painter.galley(
            Pos2::new(
                pill.center().x - galley.size().x * 0.5,
                pill.top() + (pill_h - galley.size().y) * 0.5,
            ),
            galley.clone(),
            muted,
        );
        ny += layout.notice_heights[index] + notice_gap;
    }
    slot
}

/// 相对时间文案（`Formatter.RelativeDate`）：给「用户已更新照片 / 名称」两条服务胶囊用。
///
/// 秒 / 分 / 小时 / 天 / 月 / 年逐档取 Unigram 的 `*Ago` / `*sAgo` 语言包键；中文
/// 「2 天前」走 `DaysAgo`，英文 count == 1 用 `MinuteAgo` 等单数键。
pub fn relative_time_text(timestamp: i64, now: i64) -> String {
    let elapsed = (now - timestamp).max(0);
    if elapsed < 60 {
        return i18n::tr("LessMinuteAgo", "刚刚");
    }
    if elapsed < 3_600 {
        let minutes = elapsed / 60;
        return if minutes <= 1 {
            i18n::tr("MinuteAgo", "一分钟前")
        } else {
            i18n::tr_declension("MinutesAgo", "{0} 分钟前", minutes)
        };
    }
    if elapsed < 86_400 {
        let hours = elapsed / 3_600;
        return if hours <= 1 {
            i18n::tr("HourAgo", "一小时前")
        } else {
            i18n::tr_declension("HoursAgo", "{0} 小时前", hours)
        };
    }
    let days = elapsed / 86_400;
    if days < 30 {
        return if days <= 1 {
            i18n::tr("DayAgo", "前一天")
        } else {
            i18n::tr_declension("DaysAgo", "{0} 天前", days)
        };
    }
    if days < 365 {
        let months = days / 30;
        return if months <= 1 {
            i18n::tr("MonthAgo", "一个月前")
        } else {
            i18n::tr_declension("MonthsAgo", "{0} 个月前", months)
        };
    }
    let years = days / 365;
    if years <= 1 {
        i18n::tr("YearAgo", "一年前")
    } else {
        i18n::tr_declension("YearsAgo", "{0} 年前", years)
    }
}

/// 注册年月：语言包的 `formatterMonthYear`（zh `yyyy年M月`、en `MMMM yyyy`）。
///
/// 语言包没有月份名条目，英文用内置月份表；中文 / 日文 / 韩文等 `formatterMonthYear`
/// 带「年」的按 `YYYY年M月` 输出。月份 / 年份非法返回空串（整行隐藏）。
pub fn month_year(year: i32, month: i32) -> String {
    month_year_for(year, month, &i18n::tr("formatterMonthYear", "MMMM yyyy"))
}

/// `month_year` 的可测实现：模式由调用方传入（UI 用当前语言包的 `formatterMonthYear`）。
pub fn month_year_for(year: i32, month: i32, pattern: &str) -> String {
    if year <= 0 || !(1..=12).contains(&month) {
        return String::new();
    }
    if pattern.contains('年') {
        // Telegram 中文（Android 截图）：八月 2025。Unigram 用 `formatterMonthYear`
        // 的 `yyyy年M月` 得 2025年8月；这里按用户给出的参考卡用中文月份名。
        const MONTHS_CN: [&str; 12] = [
            "一月",
            "二月",
            "三月",
            "四月",
            "五月",
            "六月",
            "七月",
            "八月",
            "九月",
            "十月",
            "十一月",
            "十二月",
        ];
        return format!("{} {}", MONTHS_CN[(month - 1) as usize], year);
    }
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    format!("{} {}", MONTHS[(month - 1) as usize], year)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user() -> UserInfo {
        UserInfo {
            id: 42,
            first_name: "海边的猫".to_owned(),
            ..Default::default()
        }
    }

    fn report_add_block(account_info: Option<AccountInfoView>) -> ChatActionBarInfo {
        ChatActionBarInfo::ReportAddBlock {
            can_unarchive: false,
            account_info,
        }
    }

    #[test]
    fn report_add_block_shows_add_and_block_and_account_card() {
        let info = AccountInfoView {
            registration_month: 8,
            registration_year: 2025,
            phone_country_code: "us".to_owned(),
            ..Default::default()
        };
        let bar = report_add_block(Some(info.clone()));
        let user = user();
        assert_eq!(
            actions_for(&bar, Some(&user), true, false),
            Some(StrangerActions {
                add_contact: true,
                block: true,
                unarchive: false
            })
        );
        assert_eq!(account_for(&bar, Some(&user)), Some(&info));
    }

    #[test]
    fn contact_blocked_bot_and_no_action_bar_are_denied() {
        let bar = report_add_block(None);
        assert_eq!(actions_for(&bar, None, false, false), None);

        let mut blocked = user();
        blocked.is_contact = true;
        assert_eq!(
            actions_for(&bar, Some(&blocked), true, true),
            None,
            "已是联系人且已屏蔽：不显示任何操作"
        );

        let mut contact = user();
        contact.is_contact = true;
        assert_eq!(
            actions_for(&bar, Some(&contact), true, false),
            Some(StrangerActions {
                add_contact: false,
                block: true,
                unarchive: false
            })
        );

        let mut bot = user();
        bot.is_bot = true;
        assert_eq!(actions_for(&bar, Some(&bot), true, false), None);
        assert_eq!(account_for(&bar, Some(&bot)), None);

        assert_eq!(
            actions_for(&ChatActionBarInfo::None, Some(&user()), true, false),
            None
        );
        assert_eq!(
            actions_for(&ChatActionBarInfo::Other, Some(&user()), true, false),
            None
        );
        assert_eq!(
            account_for(&ChatActionBarInfo::AddContact, Some(&user())),
            None,
            "AddContact 不带 account_info，不能出信息卡"
        );
    }

    #[test]
    fn add_contact_branch_only_offers_add() {
        assert_eq!(
            actions_for(&ChatActionBarInfo::AddContact, Some(&user()), true, false),
            Some(StrangerActions {
                add_contact: true,
                block: false,
                unarchive: false
            })
        );
        let mut contact = user();
        contact.is_contact = true;
        assert_eq!(
            actions_for(&ChatActionBarInfo::AddContact, Some(&contact), true, false),
            None
        );
    }

    #[test]
    fn can_unarchive_hides_add_contact_until_handled() {
        let bar = ChatActionBarInfo::ReportAddBlock {
            can_unarchive: true,
            account_info: None,
        };
        assert_eq!(
            actions_for(&bar, Some(&user()), true, false),
            Some(StrangerActions {
                add_contact: false,
                block: true,
                unarchive: true
            })
        );
    }

    #[test]
    fn month_year_formats_localized_patterns_and_hides_zero() {
        assert_eq!(month_year_for(2025, 8, "yyyy年M月"), "八月 2025");
        assert_eq!(month_year_for(2025, 8, "MMMM yyyy"), "August 2025");
        assert_eq!(month_year_for(0, 8, "MMMM yyyy"), "");
        assert_eq!(month_year_for(2025, 0, "yyyy年M月"), "");
        assert_eq!(month_year_for(2025, 13, "yyyy年M月"), "");
    }

    /// 相对时间：2 天前（中文缓存或英文兜底都得出 2 天 / 2 days 的文案）。
    #[test]
    fn relative_time_uses_days_ago_key() {
        let now = 1_700_000_000_i64;
        let text = relative_time_text(now - 2 * 86_400, now);
        let expected = i18n::tr_declension("DaysAgo", "{0} 天前", 2);
        assert_eq!(text, expected);
        let now_text = relative_time_text(now, now);
        assert_eq!(now_text, i18n::tr("LessMinuteAgo", "刚刚"));
    }
}
