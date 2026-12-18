//! 消息回应条、回应选择器与 MessageUiEvent 桥接。
//!
//! 该模块挂在 `message::actions::reactions` 下，Root 可在不改动
//! `message::mod.rs` 的情况下复用展示与事件 API；事件仍写入消息模块已有的
//! `tdeeeg-message-events` 队列，统一由 `message::take_events` 排空。
//!
//! # 几何 / 配色
//!
//! | 项 | 值 |
//! |---|---|
//! | 药丸高度 / 圆角 | 24 / 12 |
//! | 最小宽度 | 44 |
//! | 药丸间距 | 4 |
//! | emoji 图标（Unicode） | 32px 画在 24px 高的槽里（上下各出血 4） |
//! | emoji 图标（自定义 / 付费） | 20px |
//! | 计数文字 | 12px SemiBold；头像行时右边距 20 |
//! | 宽度 | iconW + textW + 8，下限 44 |
//! | 数字 vs 头像 | 总数大于最近回应者数才显示数字，否则画头像行 |
//! | 头像行 | 最多 3 个，头像 20，外环 24，环宽 2，步长 14 |
//!
//! 配色（浅色 / 深色两套，收发两套）：

use eframe::egui::{self, Rect, Sense, Ui};

use crate::data::emoji::EmojiRef;
use crate::store::message::{MessageView, Reaction};
use crate::theme;
use crate::ui::overlays::emoji_picker::{CustomEmojiGroup, Host, PickerState};
use crate::ui::pages::message::MessageUiEvent;

const EVENT_QUEUE_ID: &str = "tdeeeg-message-events";

// ── 几何（单位 pt）──────────────────────────────────────────────────
/// 药丸高度 24。
const PILL_H: f32 = 24.0;
/// 药丸圆角 12。
const PILL_RADIUS: u8 = 12;
/// 药丸最小宽度 44。
const PILL_MIN_W: f32 = 44.0;
/// 药丸之间的间距 4。
const PILL_GAP: f32 = 4.0;
/// Unicode emoji 图标的**可视**尺寸（位图方框边长）。
///
/// 药丸高 24。按「位图比药丸内高小 6」画：18pt 见方，上下各留 3——比头像（20）
/// 略小一圈，视觉重量对得齐，又不会顶到胶囊的上下圆角。
///
/// 用 `emoji::paint_centered` 按中心定位，垂直方向严格居中。
const ICON_UNICODE: f32 = 18.0;
/// 图标槽左右各留的内边距。
///
/// 药丸高 24 / 圆角 12：图标方框上下留 3 时，方框角点处胶囊边界在
/// `12 - √(12² - 9²) ≈ 4.06`，内边距必须 ≥ 它，否则位图左上 / 左下会压出圆角外。
/// 取 5，留出 1 的余量。
const ICON_PAD_X: f32 = 5.0;

/// `emoji::paint_glyph` 把字号放大成 `size * 1.22` 再画位图。
///
/// 所以要让**位图**边长等于 [ICON_UNICODE]，传给 `paint_centered` 的字号得除掉这个
/// 系数，否则位图会比图标槽宽出 22%，压到计数文字上。
fn emoji_font_for_glyph(glyph_side: f32) -> f32 {
    glyph_side / 1.22
}
/// 自定义 emoji / 付费回应的图标尺寸（与 Unicode 位图同尺寸，两个图标的视觉重量一致）。
const ICON_CUSTOM: f32 = 18.0;
/// 计数文字字号（SemiBold 12）。
const COUNT_SIZE: f32 = 12.0;
/// 计数文字左边距。
const COUNT_PAD_L: f32 = 4.0;
/// 计数文字右边距（只有数字时 8，带头像行时 20）。
const COUNT_PAD_R: f32 = 8.0;
/// 头像行：单个头像的直径。
///
/// 药丸高 24、圆角 12，右端是半径 12 的半圆，头像要**和它同心但小一圈**：
/// 外圈留 2 的边（头像 20，圆心与圆角圆心重合，到胶囊边缘还剩 2 的空隙），
/// 这样既看得出「胶囊的边界」，头像也不会顶到药丸轮廓上。
///
/// 反过来的做法错在：头像直径 = 药丸内高（24）时，头像圆和圆角半圆完全重合，
/// 胶囊右端的边界被头像吃掉，看着就是「头像就是胶囊的一部分」。
const AVATAR_ITEM: f32 = 20.0;
/// 头像行的外环直径（药丸内高；实体缺失时按这个尺寸画空心环占位）。
const AVATAR_RING: f32 = 24.0;
/// 头像行：环宽。
const AVATAR_STROKE: f32 = 2.0;
/// 头像行：相邻头像的步长（叠压效果：露出 14pt；外环 24、压掉 10）。
const AVATAR_STEP: f32 = 14.0;
/// 头像行整体左移量。
///
/// 不采用 -4 的负左边距：图标槽有 `ICON_PAD_X` 的显式内边距，再左拽 4 会让 emoji 和头像
/// 重新贴在一起（负边距会抵掉 `COUNT_PAD_L`）。保持 0，两者之间留出
/// `ICON_PAD_X + COUNT_PAD_L` = 6pt 的空隙。
const AVATAR_SHIFT: f32 = 0.0;

/// 服务消息下方回应区的宽度上限（= 432）。
const SERVICE_MAX_W: f32 = 432.0;
/// 服务消息回应区与文案胶囊之间的间距 4。
const SERVICE_TOP_PAD: f32 = 4.0;

/// 一个回应药丸的配色（四套）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PillColors {
    pub background: egui::Color32,
    pub foreground: egui::Color32,
    pub chosen_background: egui::Color32,
    pub chosen_foreground: egui::Color32,
}

impl PillColors {
    pub fn fill(self, chosen: bool) -> egui::Color32 {
        if chosen {
            self.chosen_background
        } else {
            self.background
        }
    }

    pub fn text(self, chosen: bool) -> egui::Color32 {
        if chosen {
            self.chosen_foreground
        } else {
            self.foreground
        }
    }
}

/// 取某个回应的配色（照 `ReactionsPanel` 的 `UpdateButtonColors`）。
///
/// 四组来源：`ReactionButtonBackgroundBrush` / `ReactionButtonForegroundBrush` /
/// `ReactionButtonChosenBackgroundBrush` / `ReactionButtonChosenForegroundBrush`，
/// 再按「浅色/深色」× 「自己发的/对方的」× 「付费」分叉。
pub fn pill_colors(reaction: &Reaction, outgoing: bool) -> PillColors {
    if reaction.paid {
        // 付费回应：`#40E8AB02` 底 + `#FFBF7600` 字；选中 `#FFE8AB02` 底 + 白字。
        return PillColors {
            background: egui::Color32::from_rgba_unmultiplied(0xe8, 0xab, 0x02, 0x40),
            foreground: egui::Color32::from_rgb(0xbf, 0x76, 0x00),
            chosen_background: egui::Color32::from_rgb(0xe8, 0xab, 0x02),
            chosen_foreground: egui::Color32::WHITE,
        };
    }
    match (theme::is_dark(), outgoing) {
        (false, false) => PillColors {
            background: egui::Color32::from_rgb(0xe8, 0xf5, 0xfc),
            foreground: egui::Color32::from_rgb(0x16, 0x8d, 0xcd),
            chosen_background: egui::Color32::from_rgb(0x40, 0xa7, 0xe3),
            chosen_foreground: egui::Color32::WHITE,
        },
        (false, true) => PillColors {
            background: egui::Color32::from_rgb(0xd5, 0xf1, 0xc9),
            foreground: egui::Color32::from_rgb(0x45, 0xa3, 0x2d),
            chosen_background: egui::Color32::from_rgb(0x5f, 0xbe, 0x67),
            chosen_foreground: egui::Color32::WHITE,
        },
        (true, false) => PillColors {
            background: egui::Color32::from_rgb(0x3a, 0x47, 0x54),
            foreground: egui::Color32::from_rgb(0x67, 0xbb, 0xf3),
            chosen_background: egui::Color32::from_rgb(0x6e, 0xb2, 0xee),
            chosen_foreground: egui::Color32::from_rgb(0x33, 0x39, 0x3f),
        },
        (true, true) => PillColors {
            background: egui::Color32::from_rgb(0x2b, 0x41, 0x53),
            foreground: egui::Color32::from_rgb(0x7a, 0xc3, 0xf4),
            chosen_background: egui::Color32::from_rgb(0x31, 0x8e, 0xe4),
            chosen_foreground: egui::Color32::WHITE,
        },
    }
}

/// 把 store 中的回应还原成稳定身份。自定义 emoji 的文档 id 优先于展示文本，
/// 不能因为占位字符或缺失 emoji 字符串而把两个自定义回应误当成同一个 Unicode emoji。
pub fn reaction_value(reaction: &Reaction) -> Option<EmojiRef> {
    if let Some(id) = reaction.custom_emoji_id {
        return (id > 0).then_some(EmojiRef::Custom(id));
    }
    let emoji = reaction.emoji.trim();
    (!emoji.is_empty()).then(|| EmojiRef::Unicode(emoji.to_owned()))
}

/// 回应胶囊的显示文本；自定义 emoji 在缺少贴图时用稳定占位符，不伪造 Unicode 身份。
pub fn reaction_text(reaction: &Reaction) -> Option<String> {
    let value = reaction_value(reaction)?;
    let count = reaction.count.max(0);
    Some(match value {
        EmojiRef::Unicode(emoji) => format!("{emoji} {count}"),
        EmojiRef::Custom(_) => format!("● {count}"),
    })
}

/// 只取计数字样（不含 emoji）：`ReactionsPanel` 把图标和文字分开布局。
pub fn count_text(reaction: &Reaction) -> String {
    reaction.count.max(0).to_string()
}

/// 药丸宽度：`iconW + textW + 8`，下限 44。
///
/// `Unicode` 回应用 32px 图标（出血），自定义 / 付费用 20px；不带数字（头像行）时
/// 只算头像区宽度。
fn pill_width(ui: &Ui, reaction: &Reaction, icon_w: f32) -> f32 {
    // 右侧内容宽度：显示数字时是计数文字，否则是头像行（互相重叠的头像条）。
    let content_w = if reaction.shows_count() {
        let measured = ui.painter().layout_no_wrap(
            count_text(reaction),
            egui::FontId::proportional(COUNT_SIZE),
            egui::Color32::WHITE,
        );
        let trailing = COUNT_PAD_R;
        COUNT_PAD_L + measured.size().x + trailing
    } else {
        // 头像行：第一个占满外环槽位，后续每个只多露 `AVATAR_STEP`（叠压）。
        let senders = reaction.visible_senders().len();
        let row = if senders == 0 {
            0.0
        } else {
            AVATAR_RING + (senders as f32 - 1.0) * AVATAR_STEP
        };
        // 最后一个头像的**圆心**与药丸右端圆角同心（都距右缘 `AVATAR_RING/2`），
        // 但头像本身比外环小（`AVATAR_ITEM`），所以到胶囊边缘还留着 2 的可见边界。
        COUNT_PAD_L + (row - AVATAR_SHIFT).max(0.0)
    };
    (icon_w + content_w).max(PILL_MIN_W)
}

fn push_event(ctx: &egui::Context, event: MessageUiEvent) {
    ctx.data_mut(|data| {
        let mut events = data
            .get_temp::<Vec<MessageUiEvent>>(egui::Id::unique(EVENT_QUEUE_ID))
            .unwrap_or_default();
        events.push(event);
        data.insert_temp(egui::Id::unique(EVENT_QUEUE_ID), events);
    });
}

/// 选择/取消一个已展示的回应。
pub fn emit_reaction(ctx: &egui::Context, message_id: i64, reaction: EmojiRef) {
    push_event(
        ctx,
        MessageUiEvent::Reaction {
            message_id,
            reaction,
        },
    );
}

/// 请求 Root 在指定锚点打开完整回应选择器。
pub fn emit_add_reaction(ctx: &egui::Context, message_id: i64, anchor: Rect) {
    push_event(ctx, MessageUiEvent::AddReaction { message_id, anchor });
}

/// 构造复用现有 emoji_picker 的回应选择状态。Root 只需补齐最近使用与自定义组。
pub fn picker_state(
    message_id: i64,
    anchor: Rect,
    recent: Vec<EmojiRef>,
    custom_groups: Vec<CustomEmojiGroup>,
) -> PickerState {
    let mut state = PickerState::new(Host::Reaction { message_id }).with_anchor(anchor);
    state.set_recent(recent);
    state.set_custom_groups(custom_groups);
    state
}

/// 绘制可点击回应胶囊与「添加回应」按钮，并把交互写入统一消息事件队列。
///
/// 水平流式排列、间距 4、每颗药丸 24 高 / 圆角 12 /
/// 最小宽 44。图标与文字分开布局（图标可以上下出血到药丸边界外）。
/// 返回这一帧回应条实际占用的矩形（药丸自身，不含流式布局占满的整行）；
/// 调用方用它把状态行（时间）贴到「回应那一行」的右侧。
pub fn bar(ui: &mut Ui, msg: &MessageView) -> Option<egui::Rect> {
    // 回应条画在气泡里面，标签的孔洞必须透出气泡底色而不是卡片底色。
    let backdrop = crate::ui::pages::message::bubble_fill(msg);
    bar_on(ui, msg, backdrop)
}

/// 与 [bar] 相同，但显式给出背后的底色（标签孔洞会用它「挖洞」）。
///
/// 气泡底色在 `message::bubble_fill` 里（发送方绿底 / 对方白或深灰），回应条自己
/// 拿不到，只能由调用方传进来——猜一个 `theme::card_bg()` 会在自己发的消息里画出
/// 一块白斑。
pub fn bar_on(ui: &mut Ui, msg: &MessageView, backdrop: egui::Color32) -> Option<egui::Rect> {
    if msg.reactions.is_empty() {
        return None;
    }
    if msg.reactions_are_tags {
        tag_bar(ui, msg, backdrop);
        return None;
    }
    ui.add_space(4.0);
    let inner = ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(PILL_GAP, PILL_GAP);
        for reaction in &msg.reactions {
            let Some(value) = reaction_value(reaction) else {
                continue;
            };
            let colors = pill_colors(reaction, msg.outgoing);
            let icon_w = icon_slot_width(&value, false);
            let width = pill_width(ui, reaction, icon_w);
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(width, PILL_H), Sense::click());
            paint_pill(ui, rect, reaction, &value, icon_w, colors);
            handle_reaction_click(ui, &response, msg, &value);
        }
    });
    Some(inner.response.rect)
}

/// 服务消息下方的回应条（第 1 行）。
///
/// 服务消息是整行居中的事件行，回应区在文案胶囊**下面**，对齐规则和气泡里的回应条不同：
/// 贪心分行，一行放不下就换行，**每一行**单独水平居中（不是把整块左对齐）。
/// 区域宽度上限 432，与文案之间留 4。
///
/// 配色固定取「收」的一套：只有发出的气泡会换 `Outgoing` 画笔字典，
/// `MessageService` 没有这一步，所以服务消息的回应无论 `IsOutgoing` 是什么
/// 都吃全局默认（收）配色。
pub fn bar_centered(ui: &mut Ui, msg: &MessageView, backdrop: egui::Color32) {
    if msg.reactions.is_empty() {
        return;
    }
    let tags = msg.reactions_are_tags;
    // 先量宽度：分行与「每行居中」都要知道每颗药丸的宽。
    let mut items: Vec<(&Reaction, EmojiRef, f32, f32)> = Vec::with_capacity(msg.reactions.len());
    let mut widths: Vec<f32> = Vec::with_capacity(msg.reactions.len());
    for reaction in &msg.reactions {
        let Some(value) = reaction_value(reaction) else {
            continue;
        };
        let icon_w = icon_slot_width(&value, tags);
        let width = pill_width(ui, reaction, icon_w);
        widths.push(width);
        items.push((reaction, value, icon_w, width));
    }
    if items.is_empty() {
        return;
    }
    // 与文案胶囊之间 4。
    ui.add_space(SERVICE_TOP_PAD);
    let avail = SERVICE_MAX_W.min(ui.available_width());
    if !avail.is_finite() || avail <= 0.0 {
        return;
    }
    for (row_index, (start, end, row_w)) in centered_rows(&widths, avail).into_iter().enumerate() {
        if row_index > 0 {
            // panel `Spacing = 4`：行距也是 4。
            ui.add_space(PILL_GAP);
        }
        // `HorizontalAlignment=Stretch`：整行先按面板宽度占位，再让行内药丸居中。
        let (row, _) = ui.allocate_exact_size(egui::vec2(avail, PILL_H), Sense::hover());
        let mut x = row.left() + (avail - row_w) * 0.5;
        for &(reaction, ref value, icon_w, width) in &items[start..end] {
            let rect = Rect::from_min_size(egui::pos2(x, row.top()), egui::vec2(width, PILL_H));
            x += width + PILL_GAP;
            if tags {
                // 标签不可切换选中：底色永远取常态。
                let colors = tag_colors(false);
                paint_tag_shape(ui, rect, colors.background, backdrop);
                paint_pill_content(ui, rect, reaction, value, icon_w, colors);
            } else {
                paint_pill(
                    ui,
                    rect,
                    reaction,
                    value,
                    icon_w,
                    pill_colors(reaction, false),
                );
            }
            let response = ui.allocate_rect(rect, Sense::click());
            handle_reaction_click(ui, &response, msg, value);
        }
    }
}

/// 服务消息回应区的分行结果：`(起始下标, 结束下标（开区间）, 行宽)`。
///
/// 从左往右累计，下一颗放不下
/// （`已用 + 本颗 > 可用宽度`）就另起一行；第一颗永远单独成行，不会空转出一行零宽。
fn centered_rows(widths: &[f32], avail: f32) -> Vec<(usize, usize, f32)> {
    let mut rows = Vec::new();
    let mut start = 0usize;
    let mut used = 0.0f32;
    for (index, width) in widths.iter().enumerate() {
        if index > start && used + width > avail {
            rows.push((start, index, used - PILL_GAP));
            start = index;
            used = 0.0;
        }
        used += width + PILL_GAP;
    }
    if start < widths.len() {
        rows.push((start, widths.len(), used - PILL_GAP));
    }
    rows
}

/// 图标槽宽：普通回应按 emoji 类型取，标签固定走自定义 emoji 槽。
/// 图标槽宽度（含左右内边距）：emoji / 自定义图标在这一段里居中。
fn icon_slot_width(value: &EmojiRef, tags: bool) -> f32 {
    icon_width(value, tags) + ICON_PAD_X * 2.0
}

fn icon_width(value: &EmojiRef, tags: bool) -> f32 {
    if tags {
        return ICON_CUSTOM;
    }
    match value {
        EmojiRef::Unicode(_) => ICON_UNICODE,
        EmojiRef::Custom(_) => ICON_CUSTOM,
    }
}

/// 画普通回应药丸：底色 + 图标 / 数字（不注册交互）。
fn paint_pill(
    ui: &mut Ui,
    rect: Rect,
    reaction: &Reaction,
    value: &EmojiRef,
    icon_w: f32,
    colors: PillColors,
) {
    ui.painter().rect_filled(
        rect,
        egui::CornerRadius::same(PILL_RADIUS),
        colors.fill(reaction.chosen),
    );
    paint_pill_content(ui, rect, reaction, value, icon_w, colors);
}

/// 药丸的交互：悬停手型 + 点击切换回应。
///
/// 标签也复用同一条事件（不是「选择回应」）：由 Root 决定跳转搜索。
fn handle_reaction_click(ui: &Ui, response: &egui::Response, msg: &MessageView, value: &EmojiRef) {
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if response.clicked() {
        emit_reaction(ui.ctx(), msg.id, value.clone());
    }
}

/// 标签模式。
///
/// 外观与回应药丸完全不同：高度仍 24
/// 自定义形状：左半是 5.54 圆角的矩形，右端收成尖角），并且右端内部挖一个半径 3 的孔，
/// 孔心距右边缘 11px。标签永远不可切换选中（点了只是查看），所以没有选中底色。
fn tag_bar(ui: &mut Ui, msg: &MessageView, backdrop: egui::Color32) {
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(PILL_GAP, PILL_GAP);
        for reaction in &msg.reactions {
            let Some(value) = reaction_value(reaction) else {
                continue;
            };
            let colors = tag_colors(msg.outgoing);
            let icon_w = ICON_CUSTOM;
            let width = pill_width(ui, reaction, icon_w);
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(width, PILL_H), Sense::click());
            paint_tag_shape(ui, rect, colors.background, backdrop);
            paint_pill_content(ui, rect, reaction, &value, icon_w, colors);
            handle_reaction_click(ui, &response, msg, &value);
        }
    });
}

// ── 标签形状参数（Path 数据）────────────────────────
/// 左端圆角半径（路径里的 5.54）。
const TAG_LEFT_RADIUS: f32 = 5.54;
/// 右端尖角的圆角（路径里的 3）。
const TAG_TIP_RADIUS: f32 = 3.0;
/// 右端孔洞半径。
const TAG_HOLE_RADIUS: f32 = 3.0;
/// 孔心距右边缘的距离。
const TAG_HOLE_FROM_RIGHT: f32 = 11.0;

/// 标签配色：与回应药丸同一套色系，但没有选中态（标签不可「选中」）。
fn tag_colors(outgoing: bool) -> PillColors {
    let base = pill_colors(
        &Reaction {
            emoji: String::new(),
            count: 1,
            ..Default::default()
        },
        outgoing,
    );
    PillColors {
        background: base.background,
        foreground: base.foreground,
        // 标签不切换：选中态与常态一致。
        chosen_background: base.background,
        chosen_foreground: base.foreground,
    }
}

/// 画标签外形：左侧圆角矩形收成右侧旗尖，再挖掉一个孔。
fn paint_tag_shape(ui: &Ui, rect: Rect, fill: egui::Color32, backdrop: egui::Color32) {
    let h = rect.height().min(PILL_H);
    let top = rect.center().y - h * 0.5;
    let bottom = top + h;
    let right = rect.right();
    let tip = TAG_TIP_RADIUS;
    let mid_y = rect.center().y;
    let left = rect.left();
    let r = TAG_LEFT_RADIUS.min(h * 0.5);
    let mut points = Vec::with_capacity(24);

    // 顺时针：左上圆角 → 上边 → 右端旗尖 → 下边 → 左下圆角。
    //
    // 左上圆角：圆心 (left+r, top+r)，角度从 180°（正左）转到 270°（正上）。
    for step in 0..=6 {
        let t = step as f32 / 6.0;
        let angle = std::f32::consts::PI * (1.0 + 0.5 * t);
        points.push(egui::pos2(
            left + r + r * angle.cos(),
            top + r + r * angle.sin(),
        ));
    }
    // 上边走到旗尖起点。
    points.push(egui::pos2(right - tip * 2.0, top));
    // 旗尖：向右收成一点再回来。
    points.push(egui::pos2(right - tip * 0.7, mid_y - tip * 0.55));
    points.push(egui::pos2(right, mid_y));
    points.push(egui::pos2(right - tip * 0.7, mid_y + tip * 0.55));
    points.push(egui::pos2(right - tip * 2.0, bottom));
    // 左下圆角：圆心 (left+r, bottom-r)，角度从 90°（正下）转到 180°（正左）。
    for step in 0..=6 {
        let t = step as f32 / 6.0;
        let angle = std::f32::consts::PI * (0.5 + 0.5 * t);
        points.push(egui::pos2(
            left + r + r * angle.cos(),
            bottom - r + r * angle.sin(),
        ));
    }
    ui.painter().add(egui::Shape::convex_polygon(
        points,
        fill,
        egui::Stroke::NONE,
    ));
    // 右端的孔：用**气泡底色**画一个实心圆，「挖」出背后那层颜色。
    let hole = egui::pos2(right - TAG_HOLE_FROM_RIGHT, mid_y);
    ui.painter().circle_filled(hole, TAG_HOLE_RADIUS, backdrop);
}

/// 画一颗药丸的内容：图标（左）+ 数字或头像行（右）。
fn paint_pill_content(
    ui: &mut Ui,
    rect: Rect,
    reaction: &Reaction,
    value: &EmojiRef,
    icon_w: f32,
    colors: PillColors,
) {
    let color = colors.text(reaction.chosen);
    // 图标与文字一律裁剪在药丸内：彩色 emoji 位图有额外行高，溢出会盖到数字和邻座药丸。
    // `paint_text` / `paint_cached` 都走 `ui.painter()`，所以临时收窄 Ui 的裁剪矩形即可。
    let mut pill_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    // 必须与父级裁剪求交（set_clip_rect 是替换语义）：否则药丸会把消息滚动区的
    // 裁剪矩形整个顶掉，emoji 位图能画到页头带上面。
    pill_ui.set_clip_rect(rect.shrink(1.0).intersect(ui.clip_rect()));
    let ui = &mut pill_ui;
    match value {
        EmojiRef::Unicode(emoji) => {
            let icon_rect = Rect::from_center_size(
                egui::pos2(rect.left() + icon_w * 0.5, rect.center().y),
                egui::vec2(ICON_UNICODE, ICON_UNICODE),
            );
            // 回应胶囊画的是**动态 emoji**，不是静态
            // 字形：和右键菜单顶部回应栏、回应选择器共用 `emoji::paint_reaction_anim`
            // 这同一份缓存（App 拿到 TGS 后登记，见 components/emoji.rs 反应动画小节）。
            if crate::ui::components::emoji::paint_reaction_anim(ui, emoji, icon_rect) {
                // 已就绪：动画帧由 MediaAssetRenderer 推进，并自行请求重绘。
            } else if crate::ui::components::emoji::reaction_anim_unavailable(emoji) {
                // TDLib 明确没有这个 emoji 的动画（旧 emoji / 接口失败）：退回静态字形，
                // 不能留一块永远不消失的骨架。
                //
                // 必须走 `paint_centered`：`paint_glyph` 是按**基线**定位的位图
                // `center - side/2 + size*0.08` 近似，8% 的魔法值让位图整体下移，
                // 结果就是 emoji 底边贴着药丸下沿。
                let slot = Rect::from_min_size(
                    egui::pos2(rect.left() + ICON_PAD_X, rect.top()),
                    egui::vec2(icon_w - ICON_PAD_X * 2.0, rect.height()),
                );
                crate::ui::components::emoji::paint_centered(
                    ui,
                    slot,
                    emoji,
                    emoji_font_for_glyph(ICON_UNICODE),
                    color,
                );
            } else {
                // 加载中：与最终 emoji 同尺寸的圆角骨架，不空白、不抖动。
                crate::ui::components::sticker::paint_placeholder(ui, icon_rect, None);
            }
        }
        EmojiRef::Custom(id) => {
            let icon_rect = Rect::from_center_size(
                egui::pos2(rect.left() + icon_w * 0.5, rect.center().y),
                egui::vec2(ICON_CUSTOM, ICON_CUSTOM),
            );
            if !crate::ui::components::emoji::paint_cached(ui, *id, icon_rect) {
                // 贴图未下载 / 解码失败：同尺寸圆角骨架占位，让加载状态可见。
                crate::ui::components::sticker::paint_placeholder(ui, icon_rect, None);
            }
        }
    }
    let text_left = rect.left() + icon_w + COUNT_PAD_L;
    if reaction.shows_count() {
        let galley = ui.painter().layout_no_wrap(
            count_text(reaction),
            egui::FontId::proportional(COUNT_SIZE),
            color,
        );
        let pos = egui::pos2(text_left, rect.center().y - galley.size().y * 0.5);
        ui.painter().galley(pos, galley, color);
    } else {
        paint_avatar_row(ui, rect, reaction, text_left, color);
    }
}

/// 头像行：最近 3 个回应者的圆头像（20px），外圈 24px 环宽 2，步长 14。
///
/// 只在「所有回应者都已知」（`TotalCount <= RecentSenderIds.Count`）时画头像行。
/// 头像是**真实照片**（`Reaction::sender_photos`，解析 / 增量更新时从 users 表带进来）；
/// 实体还没到、或该账号本来就没设头像时才退化成首字母色块，两者都拿不到就只画空心环——
/// 绝不伪造别人的头像。
///
/// 注意每个头像都**不要**传 `online`：回应者在线与否不该在回应条上表达，传 true 会在
/// 头像右下角会画一个绿点（在线标记），回应条不应显示它。
fn paint_avatar_row(
    ui: &Ui,
    rect: Rect,
    reaction: &Reaction,
    text_left: f32,
    ring_color: egui::Color32,
) {
    let senders = reaction.visible_senders();
    if senders.is_empty() {
        return;
    }
    // 每个头像占一个 24 见方的槽（`AVATAR_RING`），头像本身 20（`AVATAR_ITEM`）居中在里面。
    //
    // 药丸高 24 / 圆角 12，右端是半径 12 的半圆；宽度算法保证最后一个**槽**的右缘正好
    // 贴住 `rect.right()`，也就是圆心落在 `rect.right() - 12`：与圆角同心，但头像比
    // 圆角小一圈（半径 10 vs 12），胶囊边缘还能看出 2 的空隙。
    let mut x = text_left - AVATAR_SHIFT + AVATAR_RING * 0.5;
    for sender in senders {
        let center = egui::pos2(x, rect.center().y);
        let avatar = Rect::from_center_size(center, egui::vec2(AVATAR_ITEM, AVATAR_ITEM));
        match reaction.sender_display(*sender) {
            Some(display) => {
                // 有实体：画真实头像（有照片走照片，没有照片走渐变 + 首字母）。
                let deleted = crate::ui::components::avatars::is_deleted_account_name(display.name);
                crate::ui::components::avatars::paint_account(
                    ui,
                    avatar,
                    display.name,
                    display.accent,
                    display.photo,
                    deleted,
                    100,
                    // 回应条不表达在线态：这里必须是 false（否则头像右下角多一个绿点）。
                    false,
                    crate::tdlib::queue::Priority::Normal,
                );
            }
            None => {
                // 实体还没到：只画空心环占位，不编名字也不编头像。
                // 环画在头像那一圈上（不是 24 的槽），否则会和胶囊圆角一样大、糊成一片。
                ui.painter().circle_stroke(
                    avatar.center(),
                    AVATAR_ITEM * 0.5 - AVATAR_STROKE * 0.5,
                    egui::Stroke::new(AVATAR_STROKE, ring_color),
                );
            }
        }
        x += AVATAR_STEP;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reaction_identity_prefers_custom_emoji_id() {
        let reaction = Reaction {
            emoji: "placeholder".to_owned(),
            custom_emoji_id: Some(42),
            count: 3,
            chosen: true,
            ..Default::default()
        };
        assert_eq!(reaction_value(&reaction), Some(EmojiRef::Custom(42)));
        assert_eq!(reaction_text(&reaction).as_deref(), Some("● 3"));
    }

    #[test]
    fn unicode_reactions_keep_exact_text_and_nonnegative_count() {
        let reaction = Reaction {
            emoji: "  ❤️  ".to_owned(),
            custom_emoji_id: None,
            count: -2,
            chosen: false,
            ..Default::default()
        };
        assert_eq!(
            reaction_value(&reaction),
            Some(EmojiRef::Unicode("❤️".to_owned()))
        );
        assert_eq!(reaction_text(&reaction).as_deref(), Some("❤️ 0"));
    }

    #[test]
    fn invalid_reactions_are_not_selectable() {
        assert_eq!(reaction_value(&Reaction::default()), None);
        assert_eq!(
            reaction_value(&Reaction {
                emoji: "●".to_owned(),
                custom_emoji_id: Some(0),
                ..Default::default()
            }),
            None
        );
    }

    #[test]
    fn count_is_shown_only_when_some_reactors_are_unknown() {
        // 全部回应者已知：画头像行，不显示数字。
        let mut reaction = Reaction {
            emoji: "👍".to_owned(),
            count: 2,
            recent_senders: vec![1, 2],
            ..Default::default()
        };
        assert!(!reaction.shows_count());
        // 出现未知回应者：显示数字。
        reaction.count = 5;
        assert!(reaction.shows_count());
        // 头像行最多 3 个。
        reaction.recent_senders = vec![1, 2, 3, 4, 5];
        assert_eq!(reaction.visible_senders(), &[1, 2, 3]);
        assert!(!reaction.shows_count());
    }

    #[test]
    fn pill_geometry_matches_unigram() {
        assert_eq!(PILL_H, 24.0);
        assert_eq!(PILL_RADIUS, 12);
        assert_eq!(PILL_MIN_W, 44.0);
        assert_eq!(PILL_GAP, 4.0);
        // 图标比药丸内高（24）小，上下各留 3；比头像（20）略小一圈。
        assert_eq!(ICON_UNICODE, PILL_H - 6.0);
        assert_eq!(ICON_CUSTOM, ICON_UNICODE);
        // 图标内边距必须盖住胶囊圆角的收缩量，否则位图角点会压出圆角外：
        // 方框半边 = ICON_UNICODE/2，圆角半径 = PILL_RADIUS。
        let half = ICON_UNICODE * 0.5;
        let radius = PILL_RADIUS as f32;
        let corner_inset = radius - (radius * radius - half * half).max(0.0).sqrt();
        assert!(
            ICON_PAD_X > corner_inset,
            "图标会压出药丸圆角：pad={ICON_PAD_X} inset={corner_inset:.2}"
        );
        assert_eq!(COUNT_SIZE, 12.0);
        // 头像与药丸右端半径 12 的圆角**同心但小一圈**：圆心到右缘 = 12，
        // 头像半径 10，于是到胶囊边缘还留 2 的可见边界（否则头像会把圆角吃掉）。
        assert_eq!(AVATAR_RING, PILL_H);
        assert_eq!(AVATAR_ITEM, PILL_H - 4.0);
        let visible_margin = (AVATAR_RING - AVATAR_ITEM) * 0.5;
        assert_eq!(visible_margin, 2.0, "头像与胶囊圆角之间要留出可见边界");
        assert_eq!(AVATAR_STROKE, 2.0);
        // 叠压步长要比头像直径小（看得出来是叠在一起），又不能小到把脸挡完。
        assert!(AVATAR_STEP < AVATAR_ITEM && AVATAR_STEP > AVATAR_ITEM * 0.5);
        // 位图方框边长 = ICON_UNICODE：`paint_glyph` 会按 size*1.22 画，字号要除掉它。
        assert!((emoji_font_for_glyph(ICON_UNICODE) * 1.22 - ICON_UNICODE).abs() < 0.01);
    }

    /// 药丸宽度必须容得下头像行：否则头像会溢出到药丸外（已验证）。
    #[test]
    fn pill_width_fits_avatar_row() {
        egui::__run_test_ui(|ui| {
            // 3 个已知回应者 -> 头像行（不显示数字）。
            let reaction = Reaction {
                emoji: "🎉".to_owned(),
                count: 3,
                recent_senders: vec![1, 2, 3],
                ..Default::default()
            };
            // 调用方传的是**图标槽宽度**（图标 + 左右内边距）。
            let icon_slot = icon_slot_width(&EmojiRef::Unicode("🎉".to_owned()), false);
            let width = pill_width(ui, &reaction, icon_slot);
            // 头像行实际占用：图标槽 + 计数左内边距 + (24 + 2*16)。
            let needed = icon_slot + COUNT_PAD_L + (AVATAR_RING + 2.0 * AVATAR_STEP - AVATAR_SHIFT);
            assert!(
                width + 0.01 >= needed,
                "头像行会溢出：pill={width:.1} needed={needed:.1}"
            );
            // 药丸右端是半径 12 的半圆，最后一个头像的圆心要落在 `right - 12`：同心。
            let last_center = width - AVATAR_RING * 0.5;
            let expected = AVATAR_RING * 0.5 + 2.0 * AVATAR_STEP;
            assert!(
                (last_center - (icon_slot + COUNT_PAD_L + expected - AVATAR_SHIFT)).abs() < 0.01,
                "最后一个头像的圆心没和药丸右端圆角对齐：last_center={last_center:.1}"
            );
            // 显示数字时宽度至少要容纳图标 + 一位数字。
            let counted = Reaction {
                emoji: "👍".to_owned(),
                count: 12,
                recent_senders: Vec::new(),
                ..Default::default()
            };
            assert!(
                pill_width(ui, &counted, icon_slot) > icon_slot + COUNT_PAD_L,
                "数字不能被图标槽压住"
            );
            // 下限 44。
            let minimal = Reaction {
                emoji: "👍".to_owned(),
                count: 1,
                recent_senders: vec![1],
                ..Default::default()
            };
            assert!(pill_width(ui, &minimal, icon_slot) >= PILL_MIN_W);
        });
    }

    #[test]
    fn pill_colors_switch_by_theme_and_side() {
        theme::set_dark(false);
        let reaction = Reaction {
            emoji: "👍".to_owned(),
            count: 1,
            ..Default::default()
        };
        let incoming = pill_colors(&reaction, false);
        let outgoing = pill_colors(&reaction, true);
        assert_ne!(incoming.background, outgoing.background);
        assert_eq!(
            incoming.background,
            egui::Color32::from_rgb(0xe8, 0xf5, 0xfc)
        );
        assert_eq!(
            outgoing.background,
            egui::Color32::from_rgb(0xd5, 0xf1, 0xc9)
        );
        // 付费回应走金色，与收发无关。
        let paid = pill_colors(
            &Reaction {
                paid: true,
                ..Default::default()
            },
            true,
        );
        assert_eq!(
            paid.chosen_background,
            egui::Color32::from_rgb(0xe8, 0xab, 0x02)
        );
        theme::set_dark(false);
    }

    #[test]
    fn picker_targets_the_requested_message() {
        let anchor = Rect::from_min_size(egui::pos2(4.0, 5.0), egui::vec2(24.0, 16.0));
        let state = picker_state(77, anchor, Vec::new(), Vec::new());
        assert_eq!(state.host, Host::Reaction { message_id: 77 });
    }

    #[test]
    fn emitted_events_use_the_shared_message_queue() {
        let ctx = egui::Context::default();
        let anchor = Rect::from_min_size(egui::pos2(1.0, 2.0), egui::vec2(24.0, 16.0));
        emit_reaction(&ctx, 7, EmojiRef::Unicode("👍".to_owned()));
        emit_add_reaction(&ctx, 8, anchor);
        assert_eq!(
            crate::ui::pages::message::take_events(&ctx),
            vec![
                MessageUiEvent::Reaction {
                    message_id: 7,
                    reaction: EmojiRef::Unicode("👍".to_owned()),
                },
                MessageUiEvent::AddReaction {
                    message_id: 8,
                    anchor,
                },
            ]
        );
        assert!(crate::ui::pages::message::take_events(&ctx).is_empty());
    }

    #[test]
    fn reaction_bar_renders_headlessly() {
        let mut msg = MessageView::default();
        msg.id = 5;
        msg.reactions.push(Reaction {
            emoji: "👍".to_owned(),
            count: 2,
            ..Default::default()
        });
        egui::__run_test_ui(|ui| {
            ui.set_width(240.0);
            bar(ui, &msg);
        });
    }

    #[test]
    fn tag_mode_renders_headlessly_and_does_not_fill_chosen() {
        let mut msg = MessageView::default();
        msg.id = 6;
        msg.reactions_are_tags = true;
        msg.reactions.push(Reaction {
            emoji: "🔥".to_owned(),
            count: 4,
            ..Default::default()
        });
        egui::__run_test_ui(|ui| {
            ui.set_width(240.0);
            bar(ui, &msg);
        });
        // 标签不可切换：选中色与常态一致。
        let colors = tag_colors(false);
        assert_eq!(colors.chosen_background, colors.background);
        assert_eq!(colors.chosen_foreground, colors.foreground);
    }

    /// 服务消息的回应区分行照 `ReactionsPanel`：宽度上限 432，放不下才换行。
    #[test]
    fn service_rows_wrap_at_the_panel_max_width() {
        // 9 颗 44 宽药丸 + 8 个 4 间距 = 428 <= 432，一行放得下。
        let rows = centered_rows(&[44.0; 9], 432.0);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, 0);
        assert_eq!(rows[0].1, 9);
        assert!((rows[0].2 - 428.0).abs() < 0.01);

        // 第 10 颗放不下：另起一行，且新行只有它自己（行宽 = 它自己的宽）。
        let rows = centered_rows(&[44.0; 10], 432.0);
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].0, rows[0].1), (0, 9));
        assert_eq!((rows[1].0, rows[1].1), (9, 10));
        assert!((rows[1].2 - 44.0).abs() < 0.01);
    }

    /// 一颗比可用宽度还宽的药丸不能空转出一行零宽，必须自己单独占一行。
    #[test]
    fn oversized_service_pill_takes_its_own_row() {
        let rows = centered_rows(&[500.0, 44.0], 432.0);
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].0, rows[0].1), (0, 1));
        assert_eq!((rows[1].0, rows[1].1), (1, 2));
    }

    /// 服务消息的回应画在胶囊下面且居中：4pt 间距 + 24 高的药丸行。
    #[test]
    fn service_reaction_bar_sits_below_the_notice() {
        let mut msg = MessageView::default();
        msg.id = 9;
        msg.reactions.push(Reaction {
            emoji: "👍".to_owned(),
            count: 1,
            ..Default::default()
        });
        egui::__run_test_ui(|ui| {
            ui.set_width(600.0);
            // 去掉布局自带的「控件间距」，这里只量我们自己的 4 + 24。
            ui.spacing_mut().item_spacing.y = 0.0;
            let before = ui.cursor().min.y;
            bar_centered(ui, &msg, egui::Color32::WHITE);
            let after = ui.cursor().min.y;
            assert!(
                (after - before - (SERVICE_TOP_PAD + PILL_H)).abs() < 0.5,
                "服务消息回应区高度不对：before={before} after={after}"
            );
        });
    }

    /// 没有回应时服务消息不占任何高度（不能凭空多出一条空隙）。
    #[test]
    fn service_reaction_bar_is_absent_without_reactions() {
        let msg = MessageView::default();
        egui::__run_test_ui(|ui| {
            ui.set_width(400.0);
            let before = ui.cursor().min.y;
            bar_centered(ui, &msg, egui::Color32::WHITE);
            assert_eq!(ui.cursor().min.y, before);
        });
    }
}
