//! 消息翻译的显示层：三种展示方式 + 右键翻译弹窗（mode 0）+ 请求状态。
//!
//! 三个文件：
//! - `D:/GitHub/`（mode 语义：0 弹窗 / 1 气泡内附加 / 2 原位替换）
//! - `D:/GitHub/`（mode 0 弹窗：目标语言
//!   下拉 + 原文区 + 译文区（加载 / 错误 / 结果）+ 复制 / 显示原文 / 关闭）
//! - `D:/GitHub/`
//!   （mode 1 气泡内附加块）
//!
//! 状态分两处：
//! - **egui 临时数据**：译文快照（`set`，由消息页每帧写入）、弹窗（打开的消息 / 原文）、
//!   菜单用的开关与目标语言名（`set_meta`，由 `app/ui_bridge.rs` 每帧写入）。
//! - **模块级 `REQUEST_STATE`**：进行中 / 失败原因。TDLib 回包在 `App::on_p0_response` /
//!   `on_p0_ext_response` 里到达，那些方法拿不到 `egui::Context`，无法写 ctx 数据；
//!   这是唯一一处跨层共享的翻译状态，加锁范围里不做绘制。

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, FontId, Id, Rect, RichText, Sense, Stroke, Ui, Vec2};

use crate::theme;

/// 右键翻译请求的服务端超时兜底（与 `tdlib::queue` 的 15s 回收一致）。
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, Default)]
pub struct TranslationOverlay {
    /// 0 弹窗 / 1 气泡内附加 / 2 原位替换
    pub mode: usize,
    /// 目标语言展示名（如 简体中文）
    pub target_label: String,
    pub entries: Vec<(i64, String)>,
}

fn overlay_id() -> Id {
    Id::unique("tdeeeg-message-translations")
}

/// 每帧由消息页写入（切会话 / 清空译文后也要写一次空表）。
pub fn set(ctx: &egui::Context, overlay: TranslationOverlay) {
    ctx.data_mut(|data| data.insert_temp(overlay_id(), std::sync::Arc::new(overlay)));
}

pub fn overlay(ctx: &egui::Context) -> Option<std::sync::Arc<TranslationOverlay>> {
    ctx.data(|data| data.get_temp::<std::sync::Arc<TranslationOverlay>>(overlay_id()))
}

pub fn mode(ctx: &egui::Context) -> usize {
    overlay(ctx).map(|value| value.mode).unwrap_or(0)
}

/// 菜单 / 附加块用的补充快照（`app/ui_bridge.rs` 每帧写）。
#[derive(Clone, Debug)]
struct Meta {
    /// 设置 → 翻译 →「显示翻译按钮」。
    show_button: bool,
    /// 当前目标语言展示名（按 `translate::target_label` 的正确 12 项目录算，不是旧的 5 项数组）。
    target_label: String,
}

fn meta_id() -> Id {
    Id::unique("tdeeeg-message-translate-meta")
}

/// 每帧由 `ui_bridge` 写入：右键菜单开关 + 目标语言名。
pub fn set_meta(ctx: &egui::Context, show_button: bool, target_label: String) {
    ctx.data_mut(|data| {
        data.insert_temp(
            meta_id(),
            std::sync::Arc::new(Meta {
                show_button,
                target_label,
            }),
        )
    });
}

fn meta(ctx: &egui::Context) -> Option<std::sync::Arc<Meta>> {
    ctx.data(|data| data.get_temp::<std::sync::Arc<Meta>>(meta_id()))
}

pub fn target_label(ctx: &egui::Context) -> String {
    if let Some(meta) = meta(ctx) {
        if !meta.target_label.is_empty() {
            return meta.target_label.clone();
        }
    }
    overlay(ctx)
        .map(|value| value.target_label.clone())
        .unwrap_or_default()
}

/// 「显示翻译按钮」开关：快照还没写入时按开启处理（不因为一帧缺失藏掉入口）。
pub fn show_translate_button(ctx: &egui::Context) -> bool {
    meta(ctx).map(|value| value.show_button).unwrap_or(true)
}

pub fn text_for(ctx: &egui::Context, message_id: i64) -> Option<String> {
    overlay(ctx).and_then(|value| {
        value
            .entries
            .iter()
            .find(|(id, _)| *id == message_id)
            .map(|(_, text)| text.clone())
            .filter(|text| !text.trim().is_empty())
    })
}

/// 高度缓存失效签名：模式 / 译文集合一变就整体重测行高（`message/window.rs` 用它清高度缓存）。
pub fn signature(ctx: &egui::Context) -> u64 {
    use std::hash::{Hash, Hasher};
    let Some(value) = overlay(ctx) else {
        return 0;
    };
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.mode.hash(&mut hasher);
    value.entries.len().hash(&mut hasher);
    for (id, text) in &value.entries {
        id.hash(&mut hasher);
        text.len().hash(&mut hasher);
    }
    hasher.finish()
}

// ── 弹窗（mode 0）：ctx 临时数据 ─────────────────────────────

#[derive(Clone, Debug, Default)]
pub struct TranslateDialog {
    /// 打开弹窗时所在的会话：切会话要自动关掉（消息 id 只在会话内有意义）。
    pub chat_id: i64,
    pub message_id: i64,
    /// 打开弹窗时的原文（之后不随消息刷新变化，避免滚动/编辑时弹窗文字跳）。
    pub original: String,
}

fn dialog_id() -> Id {
    Id::unique("tdeeeg-message-translate-dialog")
}

/// 打开翻译弹窗（仅 mode 0）。由 `app/ui_bridge.rs` 的右键「翻译」分支调用。
///
/// 无论原文是否为空都会打开：原文为空时弹窗里写明「没有可翻译的文字」，
/// 保证「点了翻译一定有可见结果」（AGENTS 交互红线）。
pub fn open_dialog(ctx: &egui::Context, chat_id: i64, message_id: i64, original: String) {
    note_retry(message_id);
    ctx.data_mut(|data| {
        data.insert_temp(
            dialog_id(),
            std::sync::Arc::new(TranslateDialog {
                chat_id,
                message_id,
                original,
            }),
        )
    });
}

pub fn dialog(ctx: &egui::Context) -> Option<std::sync::Arc<TranslateDialog>> {
    ctx.data(|data| data.get_temp::<std::sync::Arc<TranslateDialog>>(dialog_id()))
}

pub fn close_dialog(ctx: &egui::Context) {
    ctx.data_mut(|data| data.remove::<std::sync::Arc<TranslateDialog>>(dialog_id()));
}

pub fn dialog_message_id(ctx: &egui::Context) -> Option<i64> {
    dialog(ctx).map(|value| value.message_id)
}

/// 弹窗所属会话（切会话时由 `ui_bridge` 关掉弹窗）。
pub fn dialog_chat_id(ctx: &egui::Context) -> Option<i64> {
    dialog(ctx).map(|value| value.chat_id)
}

// ── 请求状态：进行中 / 结果提示（ctx-less 回包写入） ─────────

/// 弹窗译文区的提示（不含技术细节：详情只进日志）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogNotice {
    pub text: String,
    /// true = 红色错误态；false = 中性说明（已是目标语言 / 没有可翻译文字）。
    pub error: bool,
}

#[derive(Default)]
struct RequestState {
    /// 进行中的右键翻译：message_id → 开始时刻（超时兜底）。
    pending: HashMap<i64, Instant>,
    /// 最近一次结果提示：message_id → 提示。
    notices: HashMap<i64, DialogNotice>,
}

fn requests() -> &'static Mutex<Option<RequestState>> {
    // `HashMap::new()` 不是 const，`Mutex::new` 里只能放 `Option`，首次用到时再建。
    static STATE: Mutex<Option<RequestState>> = Mutex::new(None);
    &STATE
}

fn with_requests<R>(f: impl FnOnce(&mut RequestState) -> R) -> R {
    let mut guard = requests().lock().unwrap_or_else(PoisonError::into_inner);
    f(guard.get_or_insert_with(RequestState::default))
}

fn insert_notice(message_id: i64, notice: DialogNotice) {
    with_requests(|state| {
        state.pending.remove(&message_id);
        state.notices.insert(message_id, notice);
    });
}

/// 请求发出：记录进行中状态并清掉旧提示。
pub fn begin_request(message_id: i64) {
    with_requests(|state| {
        state.notices.remove(&message_id);
        state.pending.insert(message_id, Instant::now());
    });
}

/// 拿到译文：清掉进行中 / 提示（正文由 `chat_actions.translated` 快照提供）。
pub fn note_success(message_id: i64) {
    with_requests(|state| {
        state.pending.remove(&message_id);
        state.notices.remove(&message_id);
    });
}

/// 翻译失败：清进行中并记错误态（弹窗显示本地化文案 + 重试；技术细节由调用方写日志）。
pub fn note_failure(message_id: i64) {
    insert_notice(
        message_id,
        DialogNotice {
            text: crate::i18n::tr("TranslationFailedAlert2", "翻译失败，请稍后重试"),
            error: true,
        },
    );
}

/// 原文已经是目标语言（Telegram 对此返回空译文）：不是失败，中性说明 + 不显示重试。
pub fn note_already_translated(message_id: i64) {
    insert_notice(
        message_id,
        DialogNotice {
            text: crate::translate::already_target_text(),
            error: false,
        },
    );
}

/// 这条消息没有可翻译的正文 / caption。
pub fn note_no_text(message_id: i64) {
    insert_notice(
        message_id,
        DialogNotice {
            text: crate::i18n::tr_own("这条消息没有可翻译的文字"),
            error: false,
        },
    );
}

/// 重试前清掉旧提示（不动进行中时间）。
fn note_retry(message_id: i64) {
    with_requests(|state| {
        state.notices.remove(&message_id);
    });
}

/// 「显示原文」/ 关闭弹窗：清掉该消息的请求状态。
pub fn forget(message_id: i64) {
    with_requests(|state| {
        state.pending.remove(&message_id);
        state.notices.remove(&message_id);
    });
}

pub fn is_pending(message_id: i64) -> bool {
    with_requests(|state| state.pending.contains_key(&message_id))
}

pub fn has_pending() -> bool {
    with_requests(|state| !state.pending.is_empty())
}

/// 结果提示（弹窗译文区用；不含技术细节）。
pub fn notice_for(message_id: i64) -> Option<DialogNotice> {
    with_requests(|state| state.notices.get(&message_id).cloned())
}

/// 每帧兜底：15 秒还没回包按失败处理（断网 / 请求丢失时不能让界面永远转圈）。
pub fn tick() {
    if !has_pending() {
        return;
    }
    let mut timed_out: Vec<i64> = Vec::new();
    with_requests(|state| {
        let now = Instant::now();
        state.pending.retain(|message_id, started| {
            if now.duration_since(*started) >= REQUEST_TIMEOUT {
                timed_out.push(*message_id);
                false
            } else {
                true
            }
        });
        let notice = DialogNotice {
            text: crate::i18n::tr("TranslationFailedAlert2", "翻译失败，请稍后重试"),
            error: true,
        };
        for message_id in &timed_out {
            state.notices.insert(*message_id, notice.clone());
        }
    });
    for _ in timed_out {
        crate::ui::components::toast::error(crate::i18n::tr(
            "TranslationFailedAlert2",
            "翻译失败，请稍后重试",
        ));
    }
}

/// 弹窗产生的用户动作（由 `app/ui_bridge.rs` 执行）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogEvent {
    Close,
    Copy(String),
    Retranslate { message_id: i64, target: usize },
    ShowOriginal(i64),
}

/// 圆角信息框。
fn text_box(ui: &mut Ui, text: &str, color: Color32, max_height: f32, salt: &str) {
    egui::Frame::new()
        .fill(theme::settings_bg())
        .stroke(Stroke::new(1.0, theme::divider()))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            crate::ui::components::touch_scroll::prepare(ui, salt);
            crate::ui::components::touch_scroll::vertical(salt)
                .max_height(max_height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(text).size(14.0).color(color)).wrap());
                });
        });
}

fn field_caption(ui: &mut Ui, text: &str) {
    ui.add_space(2.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
    ui.painter().text(
        rect.left_center(),
        egui::Align2::LEFT_CENTER,
        text,
        FontId::proportional(11.0),
        theme::text_faint(),
    );
    ui.add_space(2.0);
}

/// 画右键翻译弹窗（`kit::modal_dialog` 规格：遮罩 black/40 + 宽 512 + 圆角 16 +
/// 56pt 标题栏 + 60pt 底栏）。返回用户动作；没有弹窗时返回 `None`。
///
/// `current_target` 是设置里的目标语言下标（0 = 跟随语言包）：下拉改选后发 `Retranslate`，
/// 由 App 落库并重新请求。
pub fn draw_dialog(ctx: &egui::Context, current_target: usize) -> Option<DialogEvent> {
    let dialog = dialog(ctx)?;
    let message_id = dialog.message_id;
    let translated = text_for(ctx, message_id);
    let notice = notice_for(message_id);
    // 没有正文 / caption 的媒体（贴纸、无说明的相册子消息…）：原文区给占位而不是空白框。
    let original_text = if dialog.original.trim().is_empty() {
        crate::i18n::tr("NoText", "（无文本）")
    } else {
        dialog.original.clone()
    };

    // 目标语言下拉：0 跟随语言包 + 12 种（与设置页同一份顺序）。
    let mut options: Vec<String> = Vec::with_capacity(crate::translate::TARGET_OPTIONS);
    options.push(crate::i18n::tr_own("跟随语言包"));
    for (label, code) in crate::translate::TARGET_LANGS {
        options.push(format!("{label} ({code})"));
    }
    let option_labels: Vec<(&str, bool)> =
        options.iter().map(|label| (label.as_str(), true)).collect();
    let current = current_target.min(crate::translate::TARGET_OPTIONS - 1);

    let mut event: Option<DialogEvent> = None;
    let mut picked_target: Option<usize> = None;

    let title = crate::i18n::tr("TranslateMessage", "翻译");
    let original_label = crate::i18n::tr_own("原文");
    let result_label = crate::i18n::tr("TranslateMessage", "翻译");
    let to_label = crate::i18n::tr("TranslateTo", "翻译为");
    let copy_label = crate::i18n::tr("Copy", "复制译文");
    let close_label = crate::i18n::tr("Close", "关闭");
    let retry_label = crate::i18n::tr("Retry", "重试");
    let show_original_label = crate::i18n::tr("ShowOriginalButton", "显示原文");
    let loading_label = crate::i18n::tr("Loading", "正在翻译…");

    let outcome = crate::ui::components::settings_kit::modal_dialog(
        ctx,
        "message-translate-dialog",
        &title,
        512.0,
        |ui| {
            // 目标语言行（翻译为 → 下拉）
            ui.horizontal(|ui| {
                let (label_rect, _) = ui.allocate_exact_size(Vec2::new(52.0, 30.0), Sense::hover());
                ui.painter().text(
                    label_rect.left_center(),
                    egui::Align2::LEFT_CENTER,
                    &to_label,
                    FontId::proportional(13.0),
                    theme::text_muted(),
                );
                if let Some(index) = crate::ui::components::settings_kit::select_outline(
                    ui,
                    "translate-dialog-target",
                    240.0,
                    &option_labels,
                    Some(current),
                ) {
                    picked_target = Some(index);
                }
            });
            ui.add_space(8.0);
            // 原文
            field_caption(ui, &original_label);
            text_box(
                ui,
                &original_text,
                if dialog.original.trim().is_empty() {
                    theme::text_faint()
                } else {
                    theme::text_primary()
                },
                160.0,
                "translate-original",
            );
            ui.add_space(8.0);
            // 译文 / 加载 / 错误
            field_caption(ui, &result_label);
            if let Some(text) = &translated {
                text_box(ui, text, theme::text_primary(), 240.0, "translate-result");
            } else if let Some(notice) = &notice {
                text_box(
                    ui,
                    &notice.text,
                    if notice.error {
                        theme::error()
                    } else {
                        theme::text_muted()
                    },
                    120.0,
                    "translate-notice",
                );
            } else {
                egui::Frame::new()
                    .stroke(Stroke::new(1.0, theme::divider()))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(10, 12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            crate::ui::components::widgets::spinner(ui, 16.0);
                            ui.add(egui::Label::new(
                                RichText::new(&loading_label)
                                    .size(13.0)
                                    .color(theme::text_muted()),
                            ));
                        });
                    });
            }
        },
        Some(
            |ui: &mut Ui| -> crate::ui::components::settings_kit::ModalChoice {
                use crate::ui::components::settings_kit::ModalChoice;
                let mut choice = ModalChoice::None;
                if crate::ui::components::settings_kit::button(ui, &close_label, true) {
                    choice = ModalChoice::Close;
                }
                if let Some(text) = &translated {
                    if crate::ui::components::settings_kit::button(ui, &copy_label, false) {
                        event = Some(DialogEvent::Copy(text.clone()));
                    }
                    if crate::ui::components::settings_kit::button(ui, &show_original_label, false)
                    {
                        event = Some(DialogEvent::ShowOriginal(message_id));
                    }
                } else if notice.as_ref().is_some_and(|notice| notice.error)
                    && crate::ui::components::settings_kit::button(ui, &retry_label, false)
                {
                    event = Some(DialogEvent::Retranslate {
                        message_id,
                        target: current,
                    });
                }
                choice
            },
        ),
    );

    if let Some(index) = picked_target {
        if index != current {
            event = Some(DialogEvent::Retranslate {
                message_id,
                target: index,
            });
        }
    }
    if outcome.closed && event.is_none() {
        event = Some(DialogEvent::Close);
    }
    event
}

// ── 气泡内 / 原位替换 ──────────────────────────────────────

/// 气泡内附加译文块：分隔线 + 语言标签 + 关闭；返回是否点了关闭。
pub fn draw_inline(ui: &mut Ui, message_id: i64, text: &str, target_label: &str) -> bool {
    let mut closed = false;
    ui.add_space(6.0);
    let width = ui.available_width().max(1.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.center().y,
        Stroke::new(1.0, theme::divider()),
    );
    ui.add_space(6.0);
    let row_h = 16.0;
    let (row_rect, _row_resp) = ui.allocate_exact_size(Vec2::new(width, row_h), Sense::hover());
    // InlineTranslation：compact 态左侧就是语言角标（大写、主题色），不写「译文」二字。
    let label = if target_label.trim().is_empty() {
        crate::i18n::tr("TranslateMessage", "翻译")
    } else {
        target_label.to_uppercase()
    };
    ui.painter().text(
        row_rect.left_center(),
        egui::Align2::LEFT_CENTER,
        &label,
        FontId::proportional(10.0),
        theme::brand(),
    );
    let close = Rect::from_center_size(
        egui::pos2(row_rect.right() - 8.0, row_rect.center().y),
        Vec2::splat(16.0),
    );
    let close_resp = ui.interact(
        close,
        ui.scope_id().with(("close-translation", message_id)),
        Sense::click(),
    );
    crate::ui::components::icons::paint(
        ui,
        crate::ui::components::icons::Icon::Close,
        close,
        if close_resp.hovered() {
            theme::error()
        } else {
            theme::text_muted()
        },
    );
    if close_resp.clicked() {
        closed = true;
    }
    ui.add(egui::Label::new(RichText::new(text).size(14.0).color(theme::text_muted())).wrap());
    closed
}

/// 原位替换：只画译文正文（调用方负责换掉原 MessageView 的正文）。
pub fn draw_replaced(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(14.0).color(theme::text_primary())).wrap());
}

/// 原文扫光提示的进度（0..1）；动画未接，恒 1（译文直接显示）。
pub fn scan_progress(_ctx: &egui::Context) -> f32 {
    1.0
}

/// 「已翻译」小徽标（原位替换时放在时间行前面）。
pub fn paint_translated_badge(ui: &Ui, pos: egui::Pos2) -> Rect {
    let text = crate::i18n::tr_own("已翻译");
    let font = FontId::proportional(10.0);
    let galley = ui.painter().layout_no_wrap(text, font, theme::brand());
    let rect = Rect::from_min_size(pos, galley.size());
    ui.painter().galley(pos, galley, theme::brand());
    rect
}

/// 气泡底色的近似（留给替换模式做轻微高亮）。
pub fn translated_tint() -> Color32 {
    theme::brand().gamma_multiply(0.12)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialog_lives_in_ctx_and_survives_frames() {
        // 弹窗状态按 lead 的裁决放 egui 临时数据（ui_bridge 每帧绘制，ui_messages 不动）。
        let ctx = egui::Context::default();
        assert!(dialog_message_id(&ctx).is_none());
        open_dialog(&ctx, 42, 5, "hello".to_string());
        assert_eq!(dialog_message_id(&ctx), Some(5));
        assert_eq!(dialog_chat_id(&ctx), Some(42));
        assert_eq!(
            dialog(&ctx).map(|dialog| dialog.original.clone()),
            Some("hello".to_string())
        );
        close_dialog(&ctx);
        assert!(dialog_message_id(&ctx).is_none());
    }

    #[test]
    fn request_state_tracks_pending_and_failure() {
        let message_id = 9_000_101;
        begin_request(message_id);
        assert!(is_pending(message_id));
        begin_request(message_id);
        note_success(message_id);
        assert!(!is_pending(message_id));
        assert!(notice_for(message_id).is_none());

        begin_request(message_id);
        note_failure(message_id);
        assert!(!is_pending(message_id));
        let notice = notice_for(message_id).expect("失败要有提示");
        assert!(notice.error);
        // 弹窗/toast 不许出现技术细节：失败提示就是本地化文案。
        assert_eq!(
            notice.text,
            crate::i18n::tr("TranslationFailedAlert2", "翻译失败，请稍后重试")
        );
        // 重试会清掉旧提示。
        note_retry(message_id);
        assert!(notice_for(message_id).is_none());
        forget(message_id);
        assert!(!is_pending(message_id));
    }

    #[test]
    fn retry_clears_previous_failure() {
        let message_id = 9_000_003;
        begin_request(message_id);
        note_failure(message_id);
        begin_request(message_id);
        assert!(notice_for(message_id).is_none());
        assert!(is_pending(message_id));
        note_success(message_id);
    }

    #[test]
    fn neutral_notices_are_not_errors() {
        // 「已经是目标语言」/「没有可翻译文字」都不是错误态：不红、也不给重试按钮。
        let already = 9_000_011;
        note_already_translated(already);
        let notice = notice_for(already).expect("提示");
        assert!(!notice.error);
        assert_eq!(notice.text, crate::translate::already_target_text());
        let no_text = 9_000_012;
        note_no_text(no_text);
        let notice = notice_for(no_text).expect("提示");
        assert!(!notice.error);
        assert!(!notice.text.trim().is_empty());
        forget(already);
        forget(no_text);
    }

    #[test]
    fn meta_overrides_target_label_and_menu_switch() {
        let ctx = egui::Context::default();
        // 快照还没写入：菜单按开启处理，不能把右键「翻译」藏掉。
        assert!(show_translate_button(&ctx));
        assert_eq!(mode(&ctx), 0);
        set_meta(&ctx, false, "English".to_string());
        assert!(!show_translate_button(&ctx));
        assert_eq!(target_label(&ctx), "English");
        // 旧 5 项目录写进 overlay 的 target_label 不能盖掉正确目录算出来的名字。
        set(
            &ctx,
            TranslationOverlay {
                mode: 1,
                target_label: "日本語".to_string(),
                entries: vec![(7, "hello".to_string())],
            },
        );
        assert_eq!(target_label(&ctx), "English");
        assert_eq!(mode(&ctx), 1);
        assert_eq!(text_for(&ctx, 7).as_deref(), Some("hello"));
        // 空译文不算译文（避免空块 / 「显示原文」误出现）。
        set(
            &ctx,
            TranslationOverlay {
                mode: 1,
                target_label: String::new(),
                entries: vec![(8, "   ".to_string())],
            },
        );
        assert!(text_for(&ctx, 8).is_none());
    }

    #[test]
    fn signature_changes_when_translation_arrives() {
        let ctx = egui::Context::default();
        let empty = signature(&ctx);
        set(
            &ctx,
            TranslationOverlay {
                mode: 2,
                target_label: "English".to_string(),
                entries: vec![(3, "hi".to_string())],
            },
        );
        assert_ne!(signature(&ctx), empty);
    }
}
