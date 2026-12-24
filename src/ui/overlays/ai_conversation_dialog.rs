//! AI 会话管理弹窗。
//!
//! 遮罩（全屏 interact 层，black/40）+ 居中面板（宽 480、圆角 16、1pt 边框）：
//! - 头部：右上 32 关闭圆钮、标题 18「会话管理」、副标题 12 灰（会话跟随当前聊天）、
//!   左下品牌色「+ 新建会话」按钮；
//! - 列表：最高 360 内滚，行 padding 16/10；选中行 brand 8% 底 + 左侧 16 对勾；
//!   标题 14 截断，副标题 11「N 次请求 · 上下文 used/limit · 更新时间」；
//!   右侧「打开」/ brand「当前」/ 28x28 重命名（Pencil）/ 删除（Trash2，hover 红）；
//! - 重命名：行内输入框（高 28、圆角 6），Enter 提交、Esc 取消；
//! - 删除：再弹一张 360x150 确认小卡（取消 / 删除）。
//!
//! 只渲染 props、不读 App / Settings：数据由调用方喂，交互结果用 [AiConversationAction] 回传。

use eframe::egui::{
    self, Color32, CornerRadius, FontId, Id, Margin, Pos2, Rect, Sense, Stroke, Ui, Vec2,
};

use crate::theme;
use crate::ui::components::ai_context_info::format_tokens;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::widgets;

// ── 尺寸────────────────────────────────────
const DIALOG_W: f32 = 480.0;
const DIALOG_RADIUS: u8 = 16;
const HEADER_H: f32 = 100.0;
const PAD_X: f32 = 24.0;
const ROW_H: f32 = 56.0;
const LIST_MAX_H: f32 = 360.0;
const ROW_PAD_X: f32 = 16.0;
const ICON_BTN: f32 = 28.0;
const CONFIRM_W: f32 = 360.0;
const CONFIRM_H: f32 = 150.0;
const GUTTER: f32 = 24.0;

// ── 数据 ────────────────────────────────────────────────────────────

/// 列表里的一行（由调用方从会话记录映射而来）
#[derive(Debug, Clone)]
pub struct AiConversationRow {
    pub id: String,
    pub title: String,
    pub requests: u64,
    pub context_used: u64,
    pub context_limit: u64,
    /// 毫秒时间戳；本组件自己格式化（几秒前 / 分钟 / 小时 / 日期）
    pub updated_at: u64,
    pub active: bool,
}

/// 这一帧产生的交互结果
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiConversationAction {
    Close,
    New,
    Open(String),
    Rename(String, String),
    Delete(String),
}

/// 弹窗状态（跨帧持有：是否打开 / 正在重命名哪条 / 正在删哪条）
#[derive(Debug, Clone, Default)]
pub struct AiConversationDialogState {
    pub open: bool,
    editing: Option<(String, String)>,
    delete_confirm: Option<String>,
}

impl AiConversationDialogState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// 正在重命名的会话 id
    pub fn editing_id(&self) -> Option<&str> {
        self.editing.as_ref().map(|(id, _)| id.as_str())
    }

    pub fn rename_buffer_mut(&mut self) -> Option<&mut String> {
        self.editing.as_mut().map(|(_, buf)| buf)
    }

    /// 进入行内重命名（缓冲 = 当前标题）
    pub fn begin_rename(&mut self, id: &str, title: &str) {
        self.editing = Some((id.to_string(), title.to_string()));
    }

    pub fn cancel_rename(&mut self) {
        self.editing = None;
    }

    /// Enter 提交：标题去空白后为空则不提交（等价取消）
    pub fn commit_rename(&mut self) -> Option<AiConversationAction> {
        let (id, buf) = self.editing.take()?;
        let title = buf.trim();
        if title.is_empty() {
            return None;
        }
        Some(AiConversationAction::Rename(id, title.to_string()))
    }

    pub fn request_delete(&mut self, id: &str) {
        self.delete_confirm = Some(id.to_string());
    }

    pub fn cancel_delete(&mut self) {
        self.delete_confirm = None;
    }

    pub fn confirm_delete(&mut self) -> Option<AiConversationAction> {
        self.delete_confirm.take().map(AiConversationAction::Delete)
    }

    /// 是否有挡在前面的二次确认卡
    pub fn has_confirm(&self) -> bool {
        self.delete_confirm.is_some()
    }
}

// ── 纯逻辑（单测覆盖，不依赖渲染）───────────────────────────────────

/// 毫秒时间戳 → 相对时间（几秒前 / N 分钟前 / N 小时前 / N 天前 / 日期）
pub fn format_updated_at(now: f64, updated_at: u64) -> String {
    let now_ms = if now.is_finite() && now > 0.0 {
        now as u64
    } else {
        0
    };
    let secs = now_ms.saturating_sub(updated_at) / 1000;
    if secs < 60 {
        crate::i18n::tr_owned("own.overlays.just_now")
    } else if secs < 3600 {
        crate::i18n::tr_owned("own.overlays.minutes_ago").replacen(
            "{}",
            &(secs / 60).to_string(),
            1,
        )
    } else if secs < 86_400 {
        crate::i18n::tr_owned("own.overlays.hours_ago").replacen(
            "{}",
            &(secs / 3600).to_string(),
            1,
        )
    } else if secs < 7 * 86_400 {
        crate::i18n::tr_owned("own.overlays.days_ago").replacen(
            "{}",
            &(secs / 86_400).to_string(),
            1,
        )
    } else {
        unix_date(updated_at)
    }
}

fn unix_date(ms: u64) -> String {
    // Howard Hinnant 的 civil_from_days：只要 YYYY-MM-DD，不引 chrono
    let days = (ms / 1000).div_euclid(86_400) as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// 行副标题：「N 次请求 · 上下文 used/limit · 更新时间」
pub fn row_meta(row: &AiConversationRow, now: f64) -> String {
    let context = if row.context_limit > 0 {
        format!(
            "{}/{}",
            format_tokens(row.context_used),
            format_tokens(row.context_limit)
        )
    } else {
        crate::i18n::tr("WalletUnknown", "WalletUnknown")
    };
    crate::i18n::tr_owned("own.overlays.requests_context")
        .replacen("{}", &row.requests.to_string(), 1)
        .replacen("{}", &context, 1)
        .replacen("{}", &format_updated_at(now, row.updated_at), 1)
}

// ── 绘制辅助 ───────────────────────────────────────────────────────

/// 左上角锚点的单行省略文字（超出 max_w 时用 '…' 收尾）
fn draw_elided(ui: &Ui, pos: Pos2, text: &str, size: f32, color: Color32, max_w: f32) {
    if text.is_empty() || max_w <= 0.0 {
        return;
    }
    let mut job = egui::text::LayoutJob::single_section(
        text.to_string(),
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_w;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(pos, galley, color);
}

/// 居中文字：按翻译后的实际 galley 宽高定位，水平、垂直都真正在 center 上。
fn centered_text(ui: &Ui, center: Pos2, text: &str, size: f32, color: Color32) {
    let translated = crate::i18n::tr_owned(text);
    let galley = ui
        .painter()
        .layout_no_wrap(translated.clone(), FontId::proportional(size), color);
    let size_vec = galley.size();
    widgets::raw_text(
        ui,
        Pos2::new(center.x - size_vec.x * 0.5, center.y - size_vec.y * 0.5),
        &translated,
        size,
        color,
    );
}

/// 28x28 图标钮（hover 圆底 + 可选危险色）
fn icon_btn(ui: &Ui, rect: Rect, id: Id, icon: Icon, color: Color32, hover: Color32) -> bool {
    let resp = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() {
        ui.painter()
            .circle_filled(rect.center(), rect.width() * 0.5, theme::list_hover());
    }
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(15.0)),
        if resp.hovered() { hover } else { color },
    );
    resp.clicked()
}

/// 文字按钮：命中矩形里居中一行字（无底 / 有底两种）
fn text_button(
    ui: &Ui,
    rect: Rect,
    id: Id,
    label: &str,
    size: f32,
    color: Color32,
    fill: Option<Color32>,
    radius: u8,
) -> bool {
    let resp = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if let Some(bg) = fill {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(radius), bg);
    } else if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(4), theme::list_hover());
    }
    let tinted = if fill.is_none() && resp.hovered() {
        theme::text_primary()
    } else {
        color
    };
    centered_text(ui, rect.center(), label, size, tinted);
    resp.clicked()
}

// ── 主入口 ──────────────────────────────────────────────────────────

impl AiConversationDialogState {
    /// 每帧调用；返回这一帧的交互结果（调用方按顺序处理）。
    pub fn show(
        &mut self,
        ui: &mut Ui,
        ctx: &egui::Context,
        chat_title: &str,
        rows: &[AiConversationRow],
        now: f64,
    ) -> Vec<AiConversationAction> {
        let mut actions: Vec<AiConversationAction> = Vec::new();
        if !self.open {
            return actions;
        }
        let screen = ctx.viewport_rect();
        let panel_w = DIALOG_W.min((screen.width() - 32.0).max(280.0));
        let max_list_h = LIST_MAX_H.min((screen.height() - 200.0).max(120.0));

        // Esc：先取消重命名，再取消删除确认，最后才关弹窗
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.editing.is_some() {
                self.cancel_rename();
            } else if self.delete_confirm.is_some() {
                self.cancel_delete();
            } else {
                actions.push(AiConversationAction::Close);
            }
        }
        // Enter：只在重命名中生效（提交）
        if self.editing.is_some() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            if let Some(action) = self.commit_rename() {
                actions.push(action);
            }
        }

        // 1) 遮罩：全屏可交互层（black/40），点空白按当前层级取消
        egui::Area::new(Id::unique(("ai_conv_dialog_dim",)))
            .order(egui::Order::Foreground)
            .fixed_pos(Pos2::ZERO)
            .interactable(true)
            .show(ctx, |ui| {
                let rect = Rect::from_min_size(Pos2::ZERO, screen.size());
                let resp = ui.allocate_rect(rect, Sense::click());
                ui.painter()
                    .rect_filled(rect, 0.0, Color32::from_black_alpha(102));
                if resp.clicked() {
                    if self.editing.is_some() {
                        self.cancel_rename();
                    } else if self.delete_confirm.is_some() {
                        self.cancel_delete();
                    } else {
                        actions.push(AiConversationAction::Close);
                    }
                }
            });

        // 2) 面板
        let mut pending_new = false;
        let mut pending_close = false;
        let mut pending: Vec<AiConversationAction> = Vec::new();
        let mut begin_rename: Option<(String, String)> = None;
        let mut begin_delete: Option<String> = None;

        egui::Area::new(Id::unique(("ai_conv_dialog_panel",)))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .interactable(true)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(theme::popover_bg())
                    .stroke(Stroke::new(1.0, theme::popover_border()))
                    .corner_radius(CornerRadius::same(DIALOG_RADIUS))
                    .shadow(theme::popover_shadow())
                    .inner_margin(Margin::same(0))
                    .show(ui, |ui| {
                        ui.set_width(panel_w);
                        ui.spacing_mut().item_spacing = Vec2::ZERO;

                        // ── 头部 ──
                        let (header, _) =
                            ui.allocate_exact_size(Vec2::new(panel_w, HEADER_H), Sense::hover());
                        let left = header.left() + PAD_X;
                        widgets::text(
                            ui,
                            Pos2::new(left, header.top() + 20.0),
                            "own.common.sessions",
                            18.0,
                            theme::text_primary(),
                        );
                        let subtitle = if chat_title.trim().is_empty() {
                            crate::i18n::tr_owned(
                                "own.overlays.conversations_follow_the_current_chat",
                            )
                        } else {
                            crate::i18n::tr_owned("own.overlays.onversations_follow_the_current_ch")
                                .replacen("{}", chat_title.trim(), 1)
                        };
                        draw_elided(
                            ui,
                            Pos2::new(left, header.top() + 46.0),
                            &subtitle,
                            12.0,
                            theme::text_muted(),
                            (header.width() - PAD_X * 2.0 - 44.0).max(1.0),
                        );

                        // 右上 32 关闭圆钮
                        let close_rect = Rect::from_center_size(
                            Pos2::new(header.right() - PAD_X - 16.0, header.top() + 36.0),
                            Vec2::splat(32.0),
                        );
                        let close_resp = ui
                            .interact(
                                close_rect,
                                Id::unique("ai_conv_dialog_close"),
                                Sense::click(),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        if close_resp.hovered() {
                            ui.painter().circle_filled(
                                close_rect.center(),
                                16.0,
                                theme::list_hover(),
                            );
                        }
                        icons::paint(
                            ui,
                            Icon::Close,
                            Rect::from_center_size(close_rect.center(), Vec2::splat(18.0)),
                            theme::text_muted(),
                        );
                        if close_resp.clicked() {
                            pending_close = true;
                        }

                        // 左下「+ 新建会话」
                        let new_rect = Rect::from_min_size(
                            Pos2::new(left, header.top() + 70.0),
                            Vec2::new(112.0, 28.0),
                        );
                        let new_resp = ui
                            .interact(new_rect, Id::unique("ai_conv_dialog_new"), Sense::click())
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        let fill = if new_resp.hovered() {
                            theme::brand_hover()
                        } else {
                            theme::brand()
                        };
                        ui.painter()
                            .rect_filled(new_rect, CornerRadius::same(8), fill);
                        icons::paint(
                            ui,
                            Icon::Plus,
                            Rect::from_center_size(
                                Pos2::new(new_rect.left() + 16.0, new_rect.center().y),
                                Vec2::splat(14.0),
                            ),
                            theme::on_brand(),
                        );
                        widgets::text_left_vcenter(
                            ui,
                            new_rect.left() + 28.0,
                            new_rect.center().y,
                            "own.common.new_chat",
                            13.0,
                            theme::on_brand(),
                        );
                        if new_resp.clicked() {
                            pending_new = true;
                        }

                        // ── 列表 ──
                        if rows.is_empty() {
                            let (empty, _) =
                                ui.allocate_exact_size(Vec2::new(panel_w, 72.0), Sense::hover());
                            centered_text(
                                ui,
                                empty.center(),
                                "own.overlays.no_conversations_yet_tap_new_conversation_to_start",
                                12.0,
                                theme::text_faint(),
                            );
                        } else {
                            crate::ui::components::touch_scroll::prepare(ui, "ai_conv_dialog_list");
                            crate::ui::components::touch_scroll::vertical("ai_conv_dialog_list")
                                .max_height(max_list_h)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    let width = ui.available_width().max(1.0);
                                    for row in rows {
                                        draw_row(
                                            ui,
                                            self,
                                            row,
                                            now,
                                            width,
                                            &mut pending,
                                            &mut begin_rename,
                                            &mut begin_delete,
                                        );
                                    }
                                });
                        }
                        ui.add_space(8.0);
                    });
            });

        if pending_close {
            if self.has_confirm() {
                self.cancel_delete();
            } else {
                actions.push(AiConversationAction::Close);
            }
        }
        if pending_new {
            actions.push(AiConversationAction::New);
        }
        if let Some((id, title)) = begin_rename {
            // 同一帧里若已有重命名，新的替换旧的
            self.begin_rename(&id, &title);
        }
        if let Some(id) = begin_delete {
            self.request_delete(&id);
        }
        actions.extend(pending);

        // 3) 删除二次确认小卡（画在最上层，独立 Area）
        if let Some(id) = self.delete_confirm.clone() {
            let confirm_w = CONFIRM_W.min((screen.width() - 32.0).max(280.0));
            let title = rows
                .iter()
                .find(|r| r.id == id)
                .map(|r| r.title.clone())
                .unwrap_or_default();
            egui::Area::new(Id::unique(("ai_conv_confirm",)))
                .order(egui::Order::Tooltip)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .interactable(true)
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(theme::popover_bg())
                        .stroke(Stroke::new(1.0, theme::popover_border()))
                        .corner_radius(CornerRadius::same(DIALOG_RADIUS))
                        .shadow(theme::popover_shadow())
                        .inner_margin(Margin::same(0))
                        .show(ui, |ui| {
                            ui.set_width(confirm_w);
                            ui.spacing_mut().item_spacing = Vec2::ZERO;
                            let (card, _) = ui.allocate_exact_size(
                                Vec2::new(confirm_w, CONFIRM_H),
                                Sense::hover(),
                            );
                            let text_left = card.left() + 24.0;
                            widgets::text(
                                ui,
                                Pos2::new(text_left, card.top() + 20.0),
                                "own.overlays.delete_conversation",
                                16.0,
                                theme::text_primary(),
                            );
                            let question = crate::i18n::tr_owned(
                                "own.overlays.delete_its_message_history_will_also_be_deleted",
                            )
                            .replacen("{}", title.as_str(), 1);
                            draw_elided(
                                ui,
                                Pos2::new(text_left, card.top() + 52.0),
                                &question,
                                12.0,
                                theme::text_muted(),
                                card.width() - 48.0,
                            );

                            let btn_h = 32.0;
                            let btn_w = 88.0;
                            let btn_top = card.bottom() - 20.0 - btn_h;
                            let delete_rect = Rect::from_min_size(
                                Pos2::new(card.right() - 24.0 - btn_w, btn_top),
                                Vec2::new(btn_w, btn_h),
                            );
                            let cancel_rect = Rect::from_min_size(
                                Pos2::new(delete_rect.left() - 8.0 - btn_w, btn_top),
                                Vec2::new(btn_w, btn_h),
                            );
                            if text_button(
                                ui,
                                cancel_rect,
                                Id::unique("ai_conv_confirm_cancel"),
                                "Cancel",
                                13.0,
                                theme::text_primary(),
                                Some(theme::secondary_button_bg()),
                                8,
                            ) {
                                self.cancel_delete();
                            }
                            if text_button(
                                ui,
                                delete_rect,
                                Id::unique("ai_conv_confirm_delete"),
                                "Delete",
                                13.0,
                                Color32::WHITE,
                                Some(theme::error()),
                                8,
                            ) {
                                if let Some(action) = self.confirm_delete() {
                                    actions.push(action);
                                }
                            }
                        });
                });
        }

        actions
    }
}

/// 画一行（列表内）
fn draw_row(
    ui: &mut Ui,
    state: &mut AiConversationDialogState,
    row: &AiConversationRow,
    now: f64,
    width: f32,
    actions: &mut Vec<AiConversationAction>,
    begin_rename: &mut Option<(String, String)>,
    begin_delete: &mut Option<String>,
) {
    let (rect, row_resp) = ui.allocate_exact_size(Vec2::new(width, ROW_H), Sense::click());
    let row_resp = row_resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if row.active {
        // 选中行：brand 8% 底
        ui.painter()
            .rect_filled(rect, CornerRadius::ZERO, theme::brand_softer());
    } else if row_resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::ZERO, theme::list_hover());
    }

    let center_y = rect.center().y;
    // 左侧 16 对勾（仅选中行）
    if row.active {
        icons::paint(
            ui,
            Icon::Check,
            Rect::from_center_size(
                Pos2::new(rect.left() + ROW_PAD_X + 8.0, center_y),
                Vec2::splat(16.0),
            ),
            theme::brand(),
        );
    }

    let text_left = rect.left() + ROW_PAD_X + GUTTER;
    // 右侧控件：删除 / 重命名 / 打开|当前
    let delete_rect = Rect::from_center_size(
        Pos2::new(rect.right() - ROW_PAD_X - ICON_BTN * 0.5, center_y),
        Vec2::splat(ICON_BTN),
    );
    let rename_rect = Rect::from_center_size(
        Pos2::new(delete_rect.left() - 8.0 - ICON_BTN * 0.5, center_y),
        Vec2::splat(ICON_BTN),
    );
    let pill_right = rename_rect.left() - 8.0;

    let mut clicked_ctrl = false;
    if icon_btn(
        ui,
        delete_rect,
        Id::unique(("ai_conv_row_del", row.id.as_str())),
        Icon::Trash2,
        theme::text_muted(),
        theme::error(),
    ) {
        *begin_delete = Some(row.id.clone());
        clicked_ctrl = true;
    }
    if icon_btn(
        ui,
        rename_rect,
        Id::unique(("ai_conv_row_rename", row.id.as_str())),
        Icon::Pencil,
        theme::text_muted(),
        theme::text_primary(),
    ) {
        *begin_rename = Some((row.id.clone(), row.title.clone()));
        clicked_ctrl = true;
    }

    if row.active {
        // 「当前」brand 胶囊
        let badge = Rect::from_min_size(
            Pos2::new(pill_right - 44.0, center_y - 10.0),
            Vec2::new(44.0, 20.0),
        );
        ui.painter()
            .rect_filled(badge, CornerRadius::same(6), theme::brand());
        centered_text(
            ui,
            badge.center(),
            "own.common.current",
            11.0,
            theme::on_brand(),
        );
    } else {
        let open_rect = Rect::from_min_size(
            Pos2::new(pill_right - 44.0, center_y - 11.0),
            Vec2::new(44.0, 22.0),
        );
        if text_button(
            ui,
            open_rect,
            Id::unique(("ai_conv_row_open", row.id.as_str())),
            "BotOpen",
            12.0,
            theme::brand(),
            None,
            6,
        ) {
            actions.push(AiConversationAction::Open(row.id.clone()));
            clicked_ctrl = true;
        }
    }

    // 标题 / 副标题（或行内重命名输入框）
    let text_right = pill_right - 44.0 - 8.0;
    let text_w = (text_right - text_left).max(1.0);
    let editing_this = state.editing_id().map(|id| id == row.id).unwrap_or(false);
    if editing_this {
        let input_rect = Rect::from_min_size(
            Pos2::new(text_left, center_y - 14.0),
            Vec2::new(text_w.min(280.0), 28.0),
        );
        ui.painter()
            .rect_filled(input_rect, CornerRadius::same(6), theme::composer_surface());
        ui.painter().rect_stroke(
            input_rect,
            CornerRadius::same(6),
            Stroke::new(1.0, theme::brand()),
            egui::StrokeKind::Inside,
        );
        let edit_id = Id::unique(("ai_conv_row_input", row.id.as_str()));
        if let Some(buf) = state.rename_buffer_mut() {
            let mut child = ui.new_child(
                egui::UiBuilder::new().max_rect(input_rect.shrink2(Vec2::new(8.0, 4.0))),
            );
            let resp = child.add(
                egui::TextEdit::singleline(buf)
                    .id(edit_id)
                    .frame(egui::Frame::NONE)
                    .margin(Margin::same(0))
                    .font(FontId::proportional(14.0))
                    .text_color(theme::text_primary())
                    .desired_width(input_rect.width() - 16.0),
            );
            // 编辑期间保持焦点（Enter/Esc 才结束，不自动失焦）
            if !resp.has_focus() {
                resp.request_focus();
            }
        }
    } else {
        // 标题 + 副标题按真实行高组成一个整体，在行高里垂直居中；固定偏移在
        // 安卓 / 不同字体回退时会让两行整体偏上、像「歪了」。
        let title_h = ui
            .painter()
            .layout_no_wrap(
                row.title.clone(),
                FontId::proportional(14.0),
                theme::text_primary(),
            )
            .size()
            .y;
        let meta = row_meta(row, now);
        let meta_h = ui
            .painter()
            .layout_no_wrap(
                meta.clone(),
                FontId::proportional(11.0),
                theme::text_muted(),
            )
            .size()
            .y;
        let total_h = title_h + 2.0 + meta_h;
        let text_top = center_y - total_h * 0.5;
        draw_elided(
            ui,
            Pos2::new(text_left, text_top),
            &row.title,
            14.0,
            theme::text_primary(),
            text_w,
        );
        draw_elided(
            ui,
            Pos2::new(text_left, text_top + title_h + 2.0),
            &meta,
            11.0,
            theme::text_muted(),
            text_w,
        );
    }

    if !clicked_ctrl && row_resp.clicked() && !editing_this {
        actions.push(AiConversationAction::Open(row.id.clone()));
    }
}
