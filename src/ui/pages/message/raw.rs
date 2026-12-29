//! 长尾内容（富文本 / Widget / 清单 / 礼物 / TON / 游戏 / 发票 / 付费媒体等）。
//!
//! 统一成一张「类型图标 + 中文类型名 + 正文」的卡片；RawContent.data 是 TDLib 原始
//! content（可能是 Null），能取到真实字段就展示，取不到就退回 mock 摘要或通用占位，
//! 保证任何分支都有可见排版、且不会 panic。
//!
//! 契约见 ui/message/mod.rs 模块文档：命中本部件负责的类型时绘制并返回 true，
//! 否则不绘制任何东西、返回 false。

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui,
    UiBuilder, Vec2,
};
use serde_json::Value;
use std::sync::Arc;

use super::placeholder_box;
use crate::store::message::{
    checklist_of, ChecklistTaskView, ChecklistText, ChecklistView, MessageContent, MessageView,
    RawContent, TextEntity,
};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::rich_text;

/// 清单卡片宽度区间。
const CHECKLIST_MIN_W: f32 = 200.0;
const CHECKLIST_MAX_W: f32 = 340.0;
/// 标题行图标与图标到标题的间距（`gap-1.5` = 6）。
const TITLE_ICON: f32 = 16.0;
const TITLE_GAP: f32 = 6.0;
/// 标题下边距。
const TITLE_GAP_BOTTOM: f32 = 8.0;
/// 任务行左右内边距与上下内边距（`py-0.5` = 2）。
const TASK_PAD_X: f32 = 4.0;
const TASK_PAD_Y: f32 = 2.0;
/// 任务行圆角。
const TASK_RADIUS: u8 = 6;
/// 勾选框边长与圆角（`rounded-[5px]`）。
const CHECKBOX: f32 = 18.0;
const CHECKBOX_RADIUS: u8 = 5;
/// 勾选框与任务文字的间距。
const TASK_GAP: f32 = 8.0;
/// 完成态勾选图标边长。
const CHECK_ICON: f32 = 12.0;
/// 任务行之间的间距。
const TASK_GAP_Y: f32 = 2.0;
/// 任务文字：`text-sm leading-5`（14 / 20）；标题同为 text-sm 但语义加粗。
const TASK_TEXT_SIZE: f32 = 14.0;
const TASK_LINE_HEIGHT: f32 = 20.0;
/// 进度条上边距、高度（`h-1` = 4）、统计上边距（`mt-1.5` = 6）。
const BAR_GAP_TOP: f32 = 10.0;
const BAR_HEIGHT: f32 = 4.0;
const STATS_GAP_TOP: f32 = 6.0;
const STATS_TEXT_SIZE: f32 = 11.0;
/// 进度条宽度过渡时长。
const BAR_ANIM_SECS: f64 = 0.3;
/// 未适配 / 待更新卡片的最大宽度（web `max-w-[320px]`）。
const UNSUPPORTED_CARD_MAX_W: f32 = 320.0;
/// 卡片里的 44pt 圆形图标（web `h-11 w-11`）。
const UNSUPPORTED_ICON: f32 = 44.0;
const UNSUPPORTED_ICON_GLYPH: f32 = 20.0;
const UNSUPPORTED_GAP: f32 = 10.0;
const UNSUPPORTED_TEXT_GAP: f32 = 2.0;
const UNSUPPORTED_BUTTON_H: f32 = 32.0;
const UNSUPPORTED_BUTTON_PAD_X: f32 = 14.0;
/// web `appLinks.ts` 的两个统一反馈入口。
const PROJECT_REPO_URL: &str = "https://github.com/CatMoeCircle/tdeeeg";
const OFFICIAL_GROUP_URL: &str = "https://t.me/CatMoeCircle_Group";

pub fn draw(ui: &mut Ui, msg: &MessageView) -> bool {
    let MessageContent::Raw(raw) = &msg.content else {
        return false;
    };
    let kind = raw.kind.as_str();
    let unsupported = unsupported_card(raw);
    // 未适配 / 待更新卡片走居中提示行：scope 的布局必须继承垂直居中，
    // 否则子 UI 的 max_rect 虽铺满整行，卡片仍会贴在消息区左边。
    let _ = ui.scope_builder(
        UiBuilder::new().layout(if unsupported.is_some() {
            Layout::top_down(Align::Center)
        } else {
            Layout::top_down(Align::Min)
        }),
        |ui| {
            // 关闭默认 item_spacing（全局 6pt），卡片内间距全部用固定 pt。
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            // 宽度按类型给固定期望值（小部件满宽 460、富文本 400、其余卡片 320
            // MessageInvoiceContent 的 max-w-[320px]、礼物卡片 w-80）；只在 available 更小时收缩。
            // 清单例外：MessageChecklistContent 的容器是 min-w-[200px] max-w-[340px]
            // 实际宽度同样由内容自然宽度决定，见 [checklist_width]。
            // 清单视图只解析一次（宽度测量与绘制共用同一份，避免每帧解析两遍 JSON）。
            let checklist = (kind == "messageChecklist")
                .then(|| checklist_of(&msg.content))
                .flatten();
            let width = if let Some(card) = &unsupported {
                unsupported_card_width(ui, card)
            } else {
                match kind {
                    "messageChecklist" => checklist_width(ui, checklist.as_ref()),
                    "messageRichMessage" => ui.available_width().min(400.0),
                    _ => ui.available_width().min(320.0),
                }
            };
            ui.set_width(width);
            if let Some(card) = &unsupported {
                draw_unsupported(ui, msg, card, width);
                return;
            }
            match kind {
                "messageChecklist" => draw_checklist(ui, msg, checklist.as_ref(), width),
                // 礼物 / 抽奖 / 付费媒体：顶部一块贴纸占位、下方居中文案
                "messageGift"
                | "messageUpgradedGift"
                | "messageGiveaway"
                | "messageGiveawayCreated"
                | "messageGiveawayCompleted"
                | "messageGiveawayWinners"
                | "messageGiveawayPrizeStars"
                | "messagePaidMedia" => draw_centered(ui, raw, msg, width),
                // 其余（富文本 / 账单 / 游戏 / TON / 动态 / 未知类型）走统一左对齐卡片
                _ => draw_card(ui, raw, msg, width),
            }
        },
    );
    true
}

// ── 各形态卡片 ──────────────────────────────────────────────

/// 清单卡片的期望宽度：容器 `min-w-[200px] max-w-[340px]`。
///
/// 先用未换行的自然宽度（标题 / 最长任务行）当内容宽度，再夹到 200..340；
/// 可用宽度不足 200 时让位给可用宽度，避免撑破气泡。外层 `measured_bubble`
/// 的探针拿到的就是这个值，所以清单气泡既不会被短内容撑满，也不会超出 340。
fn checklist_width(ui: &Ui, checklist: Option<&ChecklistView>) -> f32 {
    let max = CHECKLIST_MAX_W.min(ui.available_width());
    let min = CHECKLIST_MIN_W.min(max);
    let Some(checklist) = checklist else {
        return min;
    };
    checklist_natural_width(ui, checklist).clamp(min, max)
}

/// 清单的自然内容宽度（未换行）：标题行 / 任务行里更宽的那个。
fn checklist_natural_width(ui: &Ui, checklist: &ChecklistView) -> f32 {
    let measure = |text: &str| -> f32 {
        let text = text.trim();
        if text.is_empty() {
            return 0.0;
        }
        ui.painter()
            .layout_no_wrap(
                text.to_owned(),
                FontId::proportional(TASK_TEXT_SIZE),
                Color32::PLACEHOLDER,
            )
            .size()
            .x
    };
    let title = measure(&checklist.title.text) + TITLE_ICON + TITLE_GAP;
    let task = checklist
        .tasks
        .iter()
        .map(|task| measure(&task.text.text))
        .fold(0.0f32, f32::max)
        + CHECKBOX
        + TASK_GAP
        + TASK_PAD_X * 2.0;
    title.max(task)
}

/// 清单：标题 + 任务行（勾选框 + 文本）+ 进度条 + 完成统计
/// （逐条）。
///
/// 富文本实体复用 [crate::ui::components::rich_text]：粗体 / 斜体 / 下划线 / 删除线 /
/// 剧透 / 链接都能按 TDLib entities 正确绘制。**custom emoji 会退化为文本字形**
/// （egui 侧没有按 custom_emoji_id 拉贴图的通道，见 `rich_text::entity_style` 的
/// 兜底分支）——不丢内容，只是画成普通 emoji 字符
fn draw_checklist(ui: &mut Ui, msg: &MessageView, checklist: Option<&ChecklistView>, width: f32) {
    let Some(checklist) = checklist else {
        // 解析不出清单结构（异常数据）：退回纯文本摘要，保证还有可见排版。
        let MessageContent::Raw(raw) = &msg.content else {
            return;
        };
        paragraph(
            ui,
            0.0,
            width,
            &body_text(raw, msg),
            13.0,
            theme::text_muted(),
            false,
        );
        return;
    };

    checklist_title(ui, &checklist.title, width);
    ui.add_space(TITLE_GAP_BOTTOM);

    let total = checklist.total();
    let done = checklist.done_count();
    // 任务行：只有「有勾选权限 + 非转发」才是可点状态；转发清单同样注册点击，
    // 由 App 弹出「不能编辑转发的清单」提示（见 MessageUiEvent::ChecklistTask）。
    let can_mark = checklist.can_mark_tasks_as_done;
    let forwarded = msg.forward.is_some();
    if !checklist.tasks.is_empty() {
        for (index, task) in checklist.tasks.iter().enumerate() {
            if index > 0 {
                ui.add_space(TASK_GAP_Y);
            }
            task_row(ui, msg, task, width, can_mark, forwarded);
        }
    }

    // 空清单（0 项任务）不画进度与统计（totalCount === 0 时 completedText 为空
    // 进度条宽度也是 0）。
    if total == 0 {
        return;
    }
    ui.add_space(BAR_GAP_TOP);
    let anim = bar_anim(ui, msg.id, done, total);
    let (bar, _) = ui.allocate_exact_size(Vec2::new(width, BAR_HEIGHT), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(bar, CornerRadius::same(BAR_HEIGHT as u8), track_color());
    let ratio = done as f32 / total as f32 * anim;
    if ratio > 0.0 {
        painter.rect_filled(
            Rect::from_min_size(
                bar.min,
                Vec2::new((bar.width() * ratio).max(2.0).min(bar.width()), BAR_HEIGHT),
            ),
            CornerRadius::same(BAR_HEIGHT as u8),
            theme::brand(),
        );
    }
    ui.add_space(STATS_GAP_TOP);
    if let Some(stats) = stats_text(done, total) {
        paragraph(
            ui,
            0.0,
            width,
            &stats,
            STATS_TEXT_SIZE,
            theme::text_faint(),
            false,
        );
    }
}

/// 标题行：16pt 灰色列表图标 + 富文本标题（
/// `gap-1.5` + `text-sm font-semibold leading-5`，图标 `mt-0.5 shrink-0`）。
fn checklist_title(ui: &mut Ui, title: &ChecklistText, width: f32) {
    let trimmed = title.text.trim_end();
    let text_left = TITLE_ICON + TITLE_GAP;
    let text_w = (width - text_left).max(48.0);
    let options = rich_text::Options {
        size: TASK_TEXT_SIZE,
        line_height: TASK_LINE_HEIGHT,
        color: theme::text_primary(),
        brand: theme::brand(),
        max_width: text_w,
        interactive: false,
        bold: false,
    };
    // 标题是 `font-semibold`（语义加粗）：给全文补一条 bold 实体，与已有实体取并集。
    let entities = with_emphasis(title, trimmed, "textEntityTypeBold");
    // 标题为空（TDLib 允许 checklist 没有 title）时也要占住图标行，保持保持一致。
    let text_h = if trimmed.is_empty() {
        TASK_LINE_HEIGHT
    } else {
        rich_text::height(ui, trimmed, &entities, &options)
    };
    let height = text_h.max(TASK_LINE_HEIGHT);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    // 图标 16pt，`mt-0.5` 让它略微下沉到标题首行中线。
    let icon_rect = Rect::from_min_size(
        Pos2::new(rect.left(), rect.top() + 2.0),
        Vec2::splat(TITLE_ICON),
    );
    icons::paint(ui, Icon::List, icon_rect, theme::text_faint());
    if !trimmed.is_empty() {
        let _ = rich_text::paint(
            ui,
            Pos2::new(rect.left() + text_left, rect.top()),
            trimmed,
            &entities,
            &options,
        );
    }
}

/// 一行任务：18pt 勾选框 + 富文本文字，整行可点。
///
/// 可点判定：`can_mark`（`checklist.can_mark_tasks_as_done`）或 `forwarded`。转发清单也
/// 注册点击，因为转发限制由 App 给出官方提示（[super::emit_checklist_task] →
/// `mark_checklist_task`），UI 这一侧不吞掉这次点击。
fn task_row(
    ui: &mut Ui,
    msg: &MessageView,
    task: &ChecklistTaskView,
    width: f32,
    can_mark: bool,
    forwarded: bool,
) {
    let color = if task.done {
        theme::text_faint()
    } else {
        theme::text_primary()
    };
    let text = task.text.text.trim_end();
    // 完成态整行加删除线：rich_text 只按实体画样式，所以补一条
    // 覆盖全文的 `textEntityTypeStrikethrough` 实体，实体本身的粗体 / 颜色等仍照常生效。
    let entities = with_strike(&task.text, text, task.done);
    let options = rich_text::Options {
        size: TASK_TEXT_SIZE,
        line_height: TASK_LINE_HEIGHT,
        color,
        brand: theme::brand(),
        max_width: (width - TASK_PAD_X * 2.0 - CHECKBOX - TASK_GAP).max(48.0),
        interactive: false,
        bold: false,
    };
    let text_h = if text.is_empty() {
        TASK_LINE_HEIGHT
    } else {
        rich_text::height(ui, text, &entities, &options)
    };
    let content_h = text_h.max(TASK_LINE_HEIGHT).max(CHECKBOX);
    let height = content_h + TASK_PAD_Y * 2.0;
    let size = Vec2::new(width, height);
    // hover 底色 / 复选框变蓝：只在「有勾选权限且不是转发」时给。
    let highlighted = can_mark && !forwarded;
    // 点击还要覆盖转发清单：转发限制由 App 给出官方 toast（不能编辑转发的清单），
    // UI 不吞掉这次点击。
    let clickable = can_mark || forwarded;
    // 探测阶段（sizing pass）不注册交互：探针 Ui 是 invisible 的，注册点击会让
    // 同一帧出现两份同 id 控件。
    let sense = if clickable && !ui.is_sizing_pass() {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let hovered = highlighted && response.hovered() && !ui.is_sizing_pass();
    // 行 hover 底色：`hover:bg-black/5 dark:hover:bg-white/10`，同圆角 + 裁剪。
    if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(TASK_RADIUS), hover_fill());
    }
    // 勾选框对齐首行而不是整行垂直居中：多行任务时框留在第一行。
    // 框在 20pt 行高里居中（(20 - 18) / 2 = 1pt），
    // 且单行 / 多行首行都不会偏。
    let check_rect = Rect::from_min_size(
        Pos2::new(
            rect.left() + TASK_PAD_X,
            rect.top() + TASK_PAD_Y + (TASK_LINE_HEIGHT - CHECKBOX) * 0.5,
        ),
        Vec2::splat(CHECKBOX),
    );
    let painter = ui.painter();
    if task.done {
        painter.rect_filled(
            check_rect,
            CornerRadius::same(CHECKBOX_RADIUS),
            theme::brand(),
        );
        icons::paint(
            ui,
            Icon::Check,
            Rect::from_center_size(check_rect.center(), Vec2::splat(CHECK_ICON)),
            theme::on_brand(),
        );
    } else {
        // 未完成：2pt 灰边框，hover 时变品牌色。
        let border = if hovered {
            theme::brand()
        } else {
            checkbox_border()
        };
        painter.rect_stroke(
            check_rect,
            CornerRadius::same(CHECKBOX_RADIUS),
            Stroke::new(2.0, border),
            StrokeKind::Inside,
        );
    }
    if !text.is_empty() {
        let origin = Pos2::new(
            rect.left() + TASK_PAD_X + CHECKBOX + TASK_GAP,
            rect.top() + TASK_PAD_Y + (content_h - text_h) * 0.5,
        );
        let _ = rich_text::paint(ui, origin, text, &entities, &options);
    }
    if clickable && !ui.is_sizing_pass() {
        // 手型光标只给真正可编辑的行；转发清单仍然接受点击（App 弹官方 toast）。
        let response = if highlighted {
            response.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            response
        };
        if response.clicked() {
            super::emit_checklist_task(ui.ctx(), msg.id, task.id, !task.done);
        }
    }
}

/// 礼物 / 抽奖 / 付费媒体：顶部贴纸占位 + 居中标题与正文。
fn draw_centered(ui: &mut Ui, raw: &RawContent, msg: &MessageView, width: f32) {
    let (_, title) = icon_title(raw.kind.as_str());
    let size = if raw.kind == "messagePaidMedia" {
        120.0
    } else {
        104.0
    };
    let pad = ((width - size) * 0.5).max(0.0);
    let _ = ui.horizontal(|ui| {
        ui.add_space(pad);
        placeholder_box(
            ui,
            Vec2::splat(size),
            &crate::i18n::tr_owned(media_label(raw.kind.as_str())),
            msg.accent,
            false,
        );
    });
    ui.add_space(8.0);
    centered_paragraph(
        ui,
        width,
        &crate::i18n::tr_owned(title),
        14.0,
        theme::text_primary(),
        true,
    );
    ui.add_space(3.0);
    centered_paragraph(
        ui,
        width,
        &body_text(raw, msg),
        12.0,
        theme::text_muted(),
        false,
    );
}

/// 未适配 / 待更新卡片的固定文案与跳转目标（对齐 web `MessageUnsupportedContent.vue`）。
#[derive(Debug)]
struct UnsupportedCard {
    title: String,
    detail: String,
    action: String,
    url: &'static str,
    monospace_detail: bool,
}

/// 清单有独立于正文的专用形态（可交互任务清单），不应被「未适配」分类吞掉。
/// 网页小部件本端不渲染，与礼物 / 抽奖 / 付费媒体等一样统一按未适配卡片处理。
fn has_dedicated_raw_layout(kind: &str) -> bool {
    matches!(kind, "messageChecklist")
}

/// 识别 web `MessageUnsupportedContent` 的两种状态：
/// - `messageUnsupported`：TDLib 自己都不认识，需要更新客户端，引导到仓库；
/// - 其它没有解析出正文的 Raw 类型：本端暂未适配，显示类型名并引导提交反馈。
fn unsupported_card(raw: &RawContent) -> Option<UnsupportedCard> {
    let kind = raw.kind.as_str();
    if kind == "messageUnsupported" {
        return Some(UnsupportedCard {
            title: crate::i18n::tr_owned("own.message.unsupported_title"),
            detail: crate::i18n::tr_owned("own.message.unsupported_update_hint"),
            action: crate::i18n::tr_owned("own.message.unsupported_open_repo"),
            url: PROJECT_REPO_URL,
            monospace_detail: false,
        });
    }
    if has_dedicated_raw_layout(kind) || !body_lines(raw).is_empty() {
        return None;
    }
    let detail = if kind.is_empty() {
        crate::i18n::tr_owned("own.message.content_not_supported_yet")
    } else {
        kind.to_owned()
    };
    Some(UnsupportedCard {
        title: crate::i18n::tr_owned("own.message.unsupported_not_adapted"),
        detail,
        action: crate::i18n::tr_owned("own.message.unsupported_report"),
        url: OFFICIAL_GROUP_URL,
        monospace_detail: !kind.is_empty(),
    })
}

/// 这条消息是否走未适配 / 待更新的居中提示卡片（不占头像列、不进气泡）。
pub(crate) fn is_unsupported_message(msg: &MessageView) -> bool {
    matches!(&msg.content, MessageContent::Raw(raw) if unsupported_card(raw).is_some())
}

fn unsupported_text_width(ui: &Ui, text: &str, font: FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER)
        .size()
        .x
}

fn unsupported_galley(
    ui: &Ui,
    text: &str,
    font: FontId,
    color: Color32,
    max_width: f32,
    break_anywhere: bool,
) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::text::TextFormat {
            font_id: font,
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_width.max(1.0);
    job.wrap.break_anywhere = break_anywhere;
    ui.fonts_mut(|fonts| fonts.layout_job(job))
}

fn unsupported_button_width(ui: &Ui, card: &UnsupportedCard) -> f32 {
    unsupported_text_width(ui, &card.action, FontId::proportional(14.0))
        + UNSUPPORTED_BUTTON_PAD_X * 2.0
}

/// 宽度对齐 web `w-fit max-w-[320px]`：图标 + 两行文字 + 按钮自然宽度，超过 320pt 再收缩文字区。
fn unsupported_card_width(ui: &Ui, card: &UnsupportedCard) -> f32 {
    let avail = ui.available_width().min(UNSUPPORTED_CARD_MAX_W);
    let title_w = unsupported_text_width(ui, &card.title, theme::bold_font(14.0));
    let detail_font = if card.monospace_detail {
        FontId::monospace(12.0)
    } else {
        FontId::proportional(12.0)
    };
    let detail_w = unsupported_text_width(ui, &card.detail, detail_font);
    let text_w = title_w.max(detail_w);
    (UNSUPPORTED_ICON
        + UNSUPPORTED_GAP
        + text_w
        + UNSUPPORTED_GAP
        + unsupported_button_width(ui, card))
    .min(avail)
}

/// 未适配 / 待更新卡片：44pt 深色半透明圆形 Send 图标 + 白色标题 / 次要说明 + 右侧胶囊按钮。
fn draw_unsupported(ui: &mut Ui, msg: &MessageView, card: &UnsupportedCard, width: f32) {
    let fg = theme::service_notice_text();
    let button_w = unsupported_button_width(ui, card);
    let text_w = (width - UNSUPPORTED_ICON - UNSUPPORTED_GAP * 2.0 - button_w).max(1.0);
    let title = unsupported_galley(ui, &card.title, theme::bold_font(14.0), fg, text_w, false);
    let detail_font = if card.monospace_detail {
        FontId::monospace(12.0)
    } else {
        FontId::proportional(12.0)
    };
    let detail = unsupported_galley(
        ui,
        &card.detail,
        detail_font,
        theme::service_notice_secondary_text(),
        text_w,
        card.monospace_detail,
    );
    let title_h = title.size().y;
    let text_h = title_h + UNSUPPORTED_TEXT_GAP + detail.size().y;
    let row_h = UNSUPPORTED_ICON.max(text_h);
    let (row, _) = ui.allocate_exact_size(Vec2::new(width, row_h), Sense::hover());

    let icon_rect = Rect::from_min_size(
        Pos2::new(row.left(), row.center().y - UNSUPPORTED_ICON * 0.5),
        Vec2::splat(UNSUPPORTED_ICON),
    );
    ui.painter().circle_filled(
        icon_rect.center(),
        UNSUPPORTED_ICON * 0.5,
        theme::service_notice_icon_fill(),
    );
    icons::paint(
        ui,
        Icon::Send,
        Rect::from_center_size(icon_rect.center(), Vec2::splat(UNSUPPORTED_ICON_GLYPH)),
        fg,
    );

    let text_left = icon_rect.right() + UNSUPPORTED_GAP;
    let text_top = row.center().y - text_h * 0.5;
    ui.painter()
        .galley(Pos2::new(text_left, text_top), title, fg);
    ui.painter().galley(
        Pos2::new(text_left, text_top + title_h + UNSUPPORTED_TEXT_GAP),
        detail,
        theme::service_notice_secondary_text(),
    );

    let button_rect = Rect::from_min_size(
        Pos2::new(
            row.right() - button_w,
            row.center().y - UNSUPPORTED_BUTTON_H * 0.5,
        ),
        Vec2::new(button_w, UNSUPPORTED_BUTTON_H),
    );
    let response = ui.interact(
        button_rect,
        ui.scope_id().with(("message-unsupported-action", msg.id)),
        Sense::click(),
    );
    let hovered = response.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    // web `hover:opacity-80`：悬停时背景与文字一起减淡，不换另一套颜色。
    let base_button = theme::service_notice_button_fill();
    let button_bg = if hovered {
        Color32::from_black_alpha((base_button.a() as f32 * 0.8).round() as u8)
    } else {
        base_button
    };
    let button_fg = theme::service_notice_button_text(hovered);
    ui.painter()
        .rect_filled(button_rect, CornerRadius::same(255), button_bg);
    let action = unsupported_galley(
        ui,
        &card.action,
        FontId::proportional(14.0),
        button_fg,
        button_w,
        false,
    );
    ui.painter().galley(
        Pos2::new(
            button_rect.center().x - action.size().x * 0.5,
            button_rect.center().y - action.size().y * 0.5,
        ),
        action,
        button_fg,
    );
    if response.clicked() {
        super::emit_message_event(
            ui.ctx(),
            super::MessageUiEvent::OpenLink(card.url.to_owned()),
        );
    }
}

/// 统一左对齐卡片：类型图标 + 中文类型名 + 正文（账单 / 富文本 / 游戏 / TON / 未知）。
fn draw_card(ui: &mut Ui, raw: &RawContent, msg: &MessageView, width: f32) {
    let (icon, title) = icon_title(raw.kind.as_str());
    header_row(ui, icon, title, width);
    let text_x = 44.0;
    ui.add_space(3.0);
    if let Some(amount) = highlight_amount(raw) {
        paragraph(ui, text_x, width, &amount, 15.0, theme::brand(), true);
        ui.add_space(2.0);
    }
    let body = body_text(raw, msg);
    paragraph(ui, text_x, width, &body, 12.0, theme::text_muted(), false);
}

// ── 清单绘制辅助 ────────────────────────────────────────────

/// 给整段文字追加一条覆盖全文的实体（`span` 已是 trim 后的文本，按 UTF-16 计长）。
///
/// rich_text 按实体叠加样式，所以「完成态整行删除线」「标题整行加粗」这类
/// 整体样式不需要改 rich_text 接口，补一条实体即可；已有实体（粗体 / 颜色 /
/// 剧透 / 自定义 emoji）与它取并集，不会被覆盖。
fn with_emphasis(text: &ChecklistText, trimmed: &str, kind: &str) -> Vec<TextEntity> {
    let mut entities = text.entities.clone();
    let length: usize = trimmed.chars().map(char::len_utf16).sum();
    if length == 0 {
        return entities;
    }
    entities.push(TextEntity {
        kind: kind.to_owned(),
        offset: 0,
        length: length as i32,
        url: String::new(),
        user_id: 0,
        custom_emoji_id: None,
        unix_time: 0,
        date_formatting: None,
    });
    entities
}

/// 完成态删除线：整段加 `textEntityTypeStrikethrough`。
fn with_strike(text: &ChecklistText, trimmed: &str, done: bool) -> Vec<TextEntity> {
    if !done {
        return text.entities.clone();
    }
    with_emphasis(text, trimmed, "textEntityTypeStrikethrough")
}

/// 任务行 hover 底色：`hover:bg-black/5` / `dark:hover:bg-white/10`。
fn hover_fill() -> Color32 {
    hover_fill_for(theme::is_dark())
}

/// [hover_fill] 的纯函数形态（单测不碰全局主题开关）。
fn hover_fill_for(dark: bool) -> Color32 {
    if dark {
        Color32::from_white_alpha(26)
    } else {
        Color32::from_black_alpha(13)
    }
}

/// 未完成勾选框描边：`border-gray-300 dark:border-gray-600`。
///
/// §6.1 要求颜色走 `theme::*`，这里由主题色板混出来：浅色底上把卡片底压灰、
/// 深色底上把卡片底提亮，视觉上分别落在 gray-300 / gray-600 附近。
fn checkbox_border() -> Color32 {
    checkbox_border_for(theme::is_dark())
}

/// [checkbox_border] 的纯函数形态（单测不碰全局主题开关）。
fn checkbox_border_for(dark: bool) -> Color32 {
    if dark {
        theme::blend(theme::card_bg(), Color32::WHITE, 0.30)
    } else {
        theme::blend(theme::card_bg(), Color32::BLACK, 0.22)
    }
}

/// 进度条轨道：`bg-gray-200 dark:bg-gray-700`（同 [theme::divider] 一档的灰）。
fn track_color() -> Color32 {
    theme::divider()
}

/// 进度条宽度过渡。
///
/// 起始值 = 首帧记下的完成比例，之后按 300ms 缓动追到目标比例；状态存 `ctx.data`
/// （纯视觉，不涉及 IO），动画没跑完时主动 `request_repaint`。`done` / `total`
/// 变化会重置起点，所以勾选后进度会从旧值平滑地长到新值。
fn bar_anim(ui: &Ui, msg_id: i64, done: usize, total: usize) -> f32 {
    let target = if total == 0 {
        0.0
    } else {
        done as f32 / total as f32
    };
    if ui.is_sizing_pass() {
        return target;
    }
    let now = ui.ctx().input(|input| input.time);
    let key = egui::Id::unique(("msg-checklist-bar", msg_id));
    let previous = ui.ctx().data(|data| data.get_temp::<BarAnim>(key));
    let state = match previous {
        // 目标比例没变：沿用同一段动画（可能还在从旧值追新值的途中）。
        Some(state) if (state.target - target).abs() <= 0.0005 => state,
        // 首次绘制 / 比例变了：以「上一段动画的当前值」为起点重新计时；
        // 首帧直接落在目标值（CSS 过渡只在宽度变化时触发，挂载时不从 0 长出来）。
        previous => {
            let from = previous.map_or(target, |state| state.current(now));
            let state = BarAnim {
                from,
                target,
                start: now,
            };
            ui.ctx().data_mut(|data| data.insert_temp(key, state));
            state
        }
    };
    let value = state.current(now);
    if (value - target).abs() > 0.0005 {
        ui.ctx().request_repaint();
    }
    value
}

/// 进度条动画状态：`from → target`，`start` 起算 [BAR_ANIM_SECS]。
#[derive(Debug, Clone, Copy)]
struct BarAnim {
    from: f32,
    target: f32,
    start: f64,
}

impl BarAnim {
    fn current(&self, now: f64) -> f32 {
        let t = ((now - self.start) / BAR_ANIM_SECS).clamp(0.0, 1.0) as f32;
        // ease-out cubic：起手快、收尾稳（与 poll 的选项条一致）。
        let eased = 1.0 - (1.0 - t).powi(3);
        self.from + (self.target - self.from) * eased
    }
}

/// 完成统计文案：语言包 key `TodoCompleted`（`"{1} of {0} completed"`），
/// `{0}` = 总数、`{1}` = 已完成（参数顺序）。
///
/// `total == 0` 时返回 `None`：空清单没有可显示的进度，进度条与
/// 统计整块都不画（见 [draw_checklist]）。
fn stats_text(done: usize, total: usize) -> Option<String> {
    if total == 0 {
        return None;
    }
    let template = crate::i18n::lookup_plural("TodoCompleted", done as i64)
        .unwrap_or_else(|| "{1} of {0} completed".to_string());
    Some(
        template
            .replace("{0}", &total.to_string())
            .replace("{1}", &done.to_string()),
    )
}

// ── 绘制小工具 ──────────────────────────────────────────────

/// 卡片头：32pt 圆形品牌浅底 + 类型图标 + 14px 中文类型名（微粗）。
fn header_row(ui: &mut Ui, icon: Icon, title: &str, width: f32) {
    let text_w = (width - 44.0).max(40.0);
    let color = theme::text_primary();
    // 类型名是自定义常量表，进 egui 自绘前在这里统一翻译。
    let title = crate::i18n::tr_owned(title);
    let galley = ui
        .painter()
        .layout(title, theme::bold_font(14.0), color, text_w);
    let height = (galley.size().y + 12.0).max(32.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let center = Pos2::new(rect.left() + 16.0, rect.center().y);
    let painter = ui.painter();
    painter.circle_filled(
        center,
        16.0,
        theme::blend(
            theme::card_bg(),
            theme::brand(),
            if theme::is_dark() { 0.22 } else { 0.12 },
        ),
    );
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(center, Vec2::splat(17.0)),
        theme::brand(),
    );
    let pos = Pos2::new(rect.left() + 44.0, rect.center().y - galley.size().y * 0.5);
    painter.galley(pos, galley, color);
}

/// 画一段自动换行文字（返回占用高度）；bold 换到系统真的 Bold 字体面
/// （egui 的 RichText::strong() 只改颜色，没有粗体字形）。
fn paragraph(
    ui: &mut Ui,
    x_off: f32,
    width: f32,
    text: &str,
    size: f32,
    color: Color32,
    bold: bool,
) -> f32 {
    let text = text.trim_end();
    if text.is_empty() {
        return 0.0;
    }
    let wrap = (width - x_off).max(32.0);
    let font = if bold {
        theme::bold_font(size)
    } else {
        FontId::proportional(size)
    };
    let galley = ui.painter().layout(text.to_owned(), font, color, wrap);
    let height = galley.size().y;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let pos = rect.min + Vec2::new(x_off, 0.0);
    ui.painter().galley(pos, galley, color);
    height
}

/// 居中自动换行文字（礼物 / 抽奖卡片用）。
fn centered_paragraph(ui: &mut Ui, width: f32, text: &str, size: f32, color: Color32, bold: bool) {
    let text = text.trim_end();
    if text.is_empty() {
        return;
    }
    let wrap = (width - 24.0).max(60.0);
    let font = if bold {
        theme::bold_font(size)
    } else {
        FontId::proportional(size)
    };
    let galley = ui.painter().layout(text.to_owned(), font, color, wrap);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, galley.size().y), Sense::hover());
    let x = rect.left() + ((width - galley.size().x) * 0.5).max(0.0);
    let pos = Pos2::new(x, rect.top());
    ui.painter().galley(pos, galley, color);
}

// ── 文案 / 数据解析 ─────────────────────────────────────────

/// 类型名 → (图标, 中文标题)。
fn icon_title(kind: &str) -> (Icon, &'static str) {
    match kind {
        "messageRichMessage" => (Icon::Type, "own.legacy.rich_message"),
        "messageInvoice" => (Icon::FileText, "PaymentInvoice"),
        "messageGift" => (Icon::Star, "Gift2Gift"),
        "messageUpgradedGift" => (Icon::Star, "Gift2UpgradeTitle"),
        "messageRefundedUpgradedGift" => (Icon::Star, "Gift2TransactionRefundedSent"),
        "messageTonWalletTransfer" => (Icon::Star, "own.legacy.gram_transfer"),
        "messageGame" | "messageGameScore" => (Icon::Smile, "AttachGame"),
        "messageGiveaway"
        | "messageGiveawayCreated"
        | "messageGiveawayCompleted"
        | "messageGiveawayWinners"
        | "messageGiveawayPrizeStars" => (Icon::Sparkles, "BoostingGiveaway"),
        "messagePaidMedia" => (Icon::Lock, "own.legacy.paid_media"),
        "messageStory" => (Icon::Image, "PremiumPreviewStories"),
        "messageUnsupported" => (Icon::Info, "UnsupportedMessageTitle"),
        _ => (Icon::Info, "own.legacy.unsupported_content"),
    }
}

/// 顶部媒体占位的标签（真实缩略图接入前显示在这里）。
fn media_label(kind: &str) -> &'static str {
    match kind {
        "messagePaidMedia" => "own.legacy.paid_media",
        "messageGift" | "messageUpgradedGift" => "own.legacy.gift_sticker",
        "messageGiveaway"
        | "messageGiveawayCreated"
        | "messageGiveawayCompleted"
        | "messageGiveawayWinners"
        | "messageGiveawayPrizeStars" => "own.legacy.giveaway_prize",
        _ => "SharedMediaTab2",
    }
}

/// 从 RawContent.data 抽出各 raw 类型已适配的正文行（不包含兜底文案）。
fn body_lines(raw: &RawContent) -> Vec<String> {
    let data = &raw.data;
    let mut lines: Vec<String> = Vec::new();
    match raw.kind.as_str() {
        "messageRichMessage" => {
            let blocks = data
                .pointer("/message/blocks")
                .or_else(|| data.pointer("/rich_message/blocks"))
                .and_then(Value::as_array);
            if let Some(blocks) = blocks {
                for block in blocks.iter().take(6) {
                    if let Some(line) = rich_block_line(block) {
                        lines.push(line);
                    }
                }
            }
        }
        "messageChecklist" => {
            if let Some(title) =
                text_ptr(data, "/checklist/title").or_else(|| text_ptr(data, "/list/title"))
            {
                lines.push(title);
            }
        }
        "messageInvoice" => {
            if let Some(title) = text_ptr(data, "/product_info/title") {
                lines.push(title);
            }
            if let Some(description) = text_ptr(data, "/product_info/description") {
                lines.push(description);
            }
        }
        "messageGift" => {
            if let Some(text) = text_ptr(data, "/text") {
                lines.push(text);
            }
        }
        "messageUpgradedGift" | "messageRefundedUpgradedGift" => {
            if let Some(text) = text_ptr(data, "/gift/original_details/text") {
                lines.push(text);
            }
        }
        "messageTonWalletTransfer" => {
            if let Some(comment) = text_ptr(data, "/comment") {
                lines.push(comment);
            }
            if let Some(address) = text_ptr(data, "/peer_address") {
                lines.push(
                    crate::i18n::tr_owned("own.message.wallet_address").replacen(
                        "{}",
                        &shorten(&address, 20),
                        1,
                    ),
                );
            }
        }
        "messageGame" | "messageGameScore" => {
            if let Some(title) = text_ptr(data, "/game/title") {
                lines.push(title);
            }
            if let Some(description) = text_ptr(data, "/game/description") {
                lines.push(description);
            }
            if let Some(score) = data.pointer("/score").and_then(Value::as_i64) {
                lines.push(crate::i18n::tr_owned("own.message.score").replacen(
                    "{}",
                    &score.to_string(),
                    1,
                ));
            }
        }
        "messageGiveaway" => {
            if let Some(description) = text_ptr(data, "/prize_description")
                .or_else(|| text_ptr(data, "/parameters/prize_description"))
            {
                lines.push(description);
            }
            if let Some(count) = data
                .pointer("/parameters/winner_count")
                .and_then(Value::as_i64)
            {
                lines.push(crate::i18n::tr_owned("own.message.winners").replacen(
                    "{}",
                    &count.to_string(),
                    1,
                ));
            }
            if let Some(months) = data
                .pointer("/parameters/month_count")
                .and_then(Value::as_i64)
            {
                if months > 0 {
                    lines.push(
                        crate::i18n::tr_owned("own.message.months_of_premium").replacen(
                            "{}",
                            &months.to_string(),
                            1,
                        ),
                    );
                }
            }
            if let Some(stars) = data
                .pointer("/parameters/star_count")
                .and_then(Value::as_i64)
            {
                if stars > 0 {
                    lines.push(crate::i18n::tr_owned("own.message.stars").replacen(
                        "{}",
                        &stars.to_string(),
                        1,
                    ));
                }
            }
        }
        "messageGiveawayWinners" => {
            if let Some(count) = data.pointer("/winner_count").and_then(Value::as_i64) {
                lines.push(crate::i18n::tr_owned("own.message.winners").replacen(
                    "{}",
                    &count.to_string(),
                    1,
                ));
            }
            if let Some(description) = text_ptr(data, "/prize_description") {
                lines.push(description);
            }
        }
        "messageGiveawayCreated" => {
            if let Some(stars) = data.pointer("/prize_star_count").and_then(Value::as_i64) {
                lines.push(crate::i18n::tr_owned("own.message.stars").replacen(
                    "{}",
                    &stars.to_string(),
                    1,
                ));
            }
        }
        "messageGiveawayCompleted" => {
            if let Some(count) = data.pointer("/winner_count").and_then(Value::as_i64) {
                lines.push(crate::i18n::tr_owned("own.message.winners").replacen(
                    "{}",
                    &count.to_string(),
                    1,
                ));
            }
            if let Some(unclaimed) = data
                .pointer("/unclaimed_prize_count")
                .and_then(Value::as_i64)
            {
                if unclaimed > 0 {
                    lines.push(
                        crate::i18n::tr_owned("own.message.unclaimed_prizes").replacen(
                            "{}",
                            &unclaimed.to_string(),
                            1,
                        ),
                    );
                }
            }
        }
        "messageGiveawayPrizeStars" => {
            if let Some(stars) = data.pointer("/star_count").and_then(Value::as_i64) {
                lines.push(crate::i18n::tr_owned("own.message.stars").replacen(
                    "{}",
                    &stars.to_string(),
                    1,
                ));
            }
        }
        "messagePaidMedia" => {
            if let Some(count) = data
                .pointer("/paid_media/media")
                .and_then(Value::as_array)
                .map(|media| media.len())
            {
                if count > 0 {
                    lines.push(crate::i18n::tr_owned("own.message.paid_media").replacen(
                        "{}",
                        &count.to_string(),
                        1,
                    ));
                }
            }
            if let Some(caption) = text_ptr(data, "/caption") {
                lines.push(caption);
            }
        }
        "messageStory" => {
            if let Some(id) = data.pointer("/story_id").and_then(Value::as_i64) {
                lines.push(crate::i18n::tr_owned("own.message.story").replacen(
                    "{}",
                    &id.to_string(),
                    1,
                ));
            }
        }
        _ => {}
    }
    lines
}

/// 从 RawContent.data 尽量抽出正文；抽不到时退回 mock 摘要 / 通用占位，永不为空。
fn body_text(raw: &RawContent, msg: &MessageView) -> String {
    let mut lines = body_lines(raw);

    if lines.is_empty() {
        if let Some(summary) = readable_summary(msg) {
            lines.push(summary.to_owned());
        } else if raw.kind.is_empty() {
            lines.push(crate::i18n::tr_owned("own.message.content_not_supported_yet").to_owned());
        } else {
            lines.push(
                crate::i18n::tr_owned("own.message.unsupported_message_type")
                    .replacen("{}", &raw.kind, 1),
            );
        }
    }
    lines.join("\n")
}

/// 需要突出显示的金额行（Gram 转账 / 账单）。
fn highlight_amount(raw: &RawContent) -> Option<String> {
    match raw.kind.as_str() {
        "messageTonWalletTransfer" => ton_amount(&raw.data),
        "messageInvoice" => {
            let total = raw.data.pointer("/total_amount").and_then(Value::as_i64)?;
            let currency = raw
                .data
                .pointer("/currency")
                .and_then(Value::as_str)
                .unwrap_or("CNY");
            Some(format!("{:.2} {}", total as f64 / 100.0, currency))
        }
        _ => None,
    }
}

/// TDLib 的 Gram 金额是 1e-9 为最小单位的整数（1.8.70 起为字符串），换算成 Gram 展示。
fn ton_amount(data: &Value) -> Option<String> {
    let raw = data.pointer("/amount")?;
    let value = raw.as_f64().or_else(|| {
        raw.as_str()
            .and_then(|text| text.trim().parse::<f64>().ok())
    })?;
    if !value.is_finite() {
        return None;
    }
    Some(format!(
        "{} Gram",
        trim_number((value / 1_000_000_000.0).abs())
    ))
}

fn trim_number(value: f64) -> String {
    let text = format!("{:.3}", value);
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// 富文本块 → 一行文字（标题 / 段落 / 列表项；不认识的块返回 None）。
fn rich_block_line(block: &Value) -> Option<String> {
    for key in [
        "text",
        "title",
        "subtitle",
        "header",
        "subheader",
        "footer",
        "kicker",
        "author",
    ] {
        if let Some(value) = block.get(key) {
            if let Some(text) = text_value(value) {
                return Some(text);
            }
        }
    }
    let items = block.get("items").and_then(Value::as_array)?;
    let mut lines: Vec<String> = Vec::new();
    for item in items.iter().take(4) {
        if let Some(text) = item.get("text").and_then(text_value) {
            lines.push(format!("· {}", text));
        }
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// 取 JSON 指针下的文本（formattedText / richTextPlain / 普通字符串都兼容）。
fn text_ptr(data: &Value, pointer: &str) -> Option<String> {
    text_value(data.pointer(pointer)?)
}

fn text_value(value: &Value) -> Option<String> {
    if let Some(text) = value.as_str() {
        let text = text.trim();
        return (!text.is_empty()).then(|| text.to_owned());
    }
    let inner = value
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    if inner.is_empty() {
        None
    } else {
        Some(inner.to_owned())
    }
}

/// mock 里给 Raw 消息塞的可读摘要（content_text 生成的「[messageXxx]」占位不算）。
fn readable_summary(msg: &MessageView) -> Option<&str> {
    let text = msg.text.trim();
    if text.is_empty() || (text.starts_with('[') && text.ends_with(']')) {
        None
    } else {
        Some(text)
    }
}

/// 按字符数截断（超出加省略号）。
fn shorten(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (index, ch) in text.chars().enumerate() {
        if index >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}
