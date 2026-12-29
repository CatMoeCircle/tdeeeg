//! 验证码页（AuthorizationStateWaitCode）。
//!
//! 顶部 AuthorizationStateWaitCode.tgs
//! + 验证码输入（输满自动提交）。
//!
//! 页面状态（验证码内容 / 请求锁 / 验证码说明）都在 auth::AuthSession 里，本文件只画 UI，
//! 把用户操作返回成 auth::AuthAction。「本次输入是否已自动提交过」属于瞬态，
//! 放在 egui 的临时数据里，CodePage 保持空结构体（与 App 里的字段签名一致）。

use eframe::egui::{
    self, Align, Align2, Color32, FontId, Key, Layout, Pos2, Rect, RichText, Sense, Stroke,
    StrokeKind, TextEdit, Ui, UiBuilder, Vec2,
};

use crate::auth::{AuthAction, AuthPending, AuthSession};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::{loaders, sticker};

/// 内容列宽。
const COL_W: f32 = 360.0;
/// 顶部贴纸边长。
const ART: f32 = 160.0;
/// 验证码动画（assets/animations/AuthorizationStateWaitCode.tgs）。
const ART_PATH: &str = "assets/animations/AuthorizationStateWaitCode.tgs";
/// 验证码最多位数。
const MAX_LEN: usize = 8;

#[derive(Default)]
pub struct CodePage;

pub fn ui(_page: &mut CodePage, ui: &mut Ui, auth: &mut AuthSession) -> Vec<AuthAction> {
    let mut actions = Vec::new();
    let avail = ui.available_rect_before_wrap();
    let code_len = auth
        .code_info()
        .map(|info| info.length)
        .filter(|len| *len > 0)
        .unwrap_or(5);
    // （ConvertType）的默认说明是 SentAppCode
    // 官方值带 Markdown 标记（**Telegram**），这里的 label 不解析 Markdown，去掉星号。
    let desc = auth
        .code_info()
        .map(|info| info.kind.description().to_owned())
        .unwrap_or_else(|| {
            crate::i18n::tr(
                "SentAppCode",
                "我们已向您其它设备上的 Telegram 应用发送了一条验证码消息。",
            )
            .replace("**", "")
        });
    let phone = auth
        .code_info()
        .map(|info| info.phone_number.trim_start_matches('+').to_owned())
        .filter(|number| !number.is_empty())
        .map(|number| format!("+{number}"))
        .unwrap_or_default();

    // 垂直居中：按 间距先量出内容总高
    //（160 + 8 + 标题 + 8 + 说明 + 24 + [号码 + 16] + 40 + 8 + 40）。
    let title = crate::i18n::tr("YourCode", "YourCode");
    let title_h = text_height(ui, &title, 20.0, COL_W);
    let desc_h = text_height(ui, &desc, 14.0, COL_W);
    let phone_h = if phone.is_empty() {
        0.0
    } else {
        text_height(ui, &phone, 12.0, COL_W)
    };
    let total_h = ART
        + 8.0
        + title_h
        + 8.0
        + desc_h
        + 24.0
        + if phone.is_empty() {
            0.0
        } else {
            phone_h + 16.0
        }
        + 40.0
        + 8.0
        + 40.0;
    let top = avail.top() + ((avail.height() - total_h) * 0.5).max(10.0);
    let col = Rect::from_min_size(
        Pos2::new(avail.center().x - COL_W * 0.5, top),
        Vec2::new(COL_W, total_h),
    );

    ui.scope_builder(
        UiBuilder::new()
            .max_rect(col)
            .layout(Layout::top_down(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;

            // 顶部 TGS：固定 160 方框；素材缺失时图标 + 灰字兜底
            let (art_rect, _) = ui.allocate_exact_size(Vec2::splat(ART), Sense::hover());
            let mut art_ui = ui.new_child(UiBuilder::new().max_rect(art_rect));
            if !sticker::asset_once(&mut art_ui, ART_PATH, ART) {
                art_fallback(ui, art_rect);
            }
            ui.add_space(8.0);
            ui.label(
                RichText::new(&title)
                    .font(theme::bold_font(20.0))
                    .color(theme::text_primary()),
            );
            ui.add_space(8.0);
            ui.label(RichText::new(&desc).size(14.0).color(theme::text_muted()));
            ui.add_space(24.0);
            if !phone.is_empty() {
                ui.label(RichText::new(&phone).size(12.0).color(theme::text_faint()));
                ui.add_space(16.0);
            }

            // 验证码输入：40pt 高、圆角 10、1px 描边、数字居中
            let (row_rect, _) = ui.allocate_exact_size(Vec2::new(COL_W, 40.0), Sense::hover());
            let input = code_input(ui, row_rect, auth);

            // 输满自动提交：同一帧最多一次，同一串数字只自动提交一次
            //（请求失败后 App 会解锁 pending，但输入内容还在，不能每帧重发）。
            let auto_id = egui::Id::unique("login_code_last_auto");
            if auth.code.len() < code_len {
                ui.ctx()
                    .data_mut(|data| data.insert_temp(auto_id, String::new()));
            }
            let last_auto = ui
                .ctx()
                .data_mut(|data| data.get_temp::<String>(auto_id))
                .unwrap_or_default();
            let auto = !auth.is_pending() && auth.code.len() >= code_len && auth.code != last_auto;
            if (input.enter || auto) && !auth.code.is_empty() && !auth.is_pending() {
                let code = auth.code.clone();
                auth.set_pending(AuthPending::Code);
                ui.ctx()
                    .data_mut(|data| data.insert_temp(auto_id, code.clone()));
                actions.push(AuthAction::CheckCode(code));
            }

            // 「下一步」按钮
            ui.add_space(8.0);
            let enabled = !auth.code.is_empty() && !auth.is_pending();
            let clicked = submit_button(ui, auth.is_pending(), enabled);
            if clicked && enabled {
                let code = auth.code.clone();
                auth.set_pending(AuthPending::Code);
                actions.push(AuthAction::CheckCode(code));
            }
        },
    );

    actions
}

/// 验证码输入框的绘制结果。
struct InputOutcome {
    /// 这一帧在输入框里按了 Enter。
    enter: bool,
}

/// 画 40pt 圆角输入框（数字、居中、18pt），返回 Enter 状态。
fn code_input(ui: &mut Ui, rect: Rect, auth: &mut AuthSession) -> InputOutcome {
    let pending = auth.is_pending();
    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + 12.0, rect.top()),
        Pos2::new(rect.right() - 12.0, rect.bottom()),
    );
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let edit = TextEdit::singleline(&mut auth.code)
        .frame(egui::Frame::NONE)
        .margin(egui::Margin::same(0))
        .desired_width(inner.width())
        .align(eframe::egui::Align2::CENTER_CENTER)
        .font(FontId::proportional(18.0))
        .text_color(theme::text_primary())
        .hint_text(
            RichText::new(crate::i18n::tr("Code", "PasswordCode"))
                .size(16.0)
                .color(theme::text_faint()),
        );
    let response = child.add_enabled(!pending, edit);
    if response.changed() {
        auth.code.retain(|ch| ch.is_ascii_digit());
        if auth.code.len() > MAX_LEN {
            auth.code.truncate(MAX_LEN);
        }
    }
    autofocus_once(ui, &response, "login_code_autofocus");

    // 描边画在控件之后：只有 1px 线，不会压住文字
    let border = if response.has_focus() || !auth.code.is_empty() {
        theme::brand()
    } else {
        theme::divider()
    };
    ui.painter()
        .rect_stroke(rect, 10.0, Stroke::new(1.0, border), StrokeKind::Inside);

    InputOutcome {
        enter: (response.has_focus() || response.lost_focus())
            && ui.input(|input| input.key_pressed(Key::Enter)),
    }
}

/// 「下一步」主按钮：40pt、圆角 10、全宽；pending 时显示微型加载指示 + 「提交中…」。
fn submit_button(ui: &mut Ui, pending: bool, enabled: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(COL_W, 40.0), Sense::click());
    let fill = if !enabled {
        // disabled 时 bg-gray-200 dark:bg-gray-700
        theme::hover_bg()
    } else if response.hovered() {
        // hover：bg-blue-600（品牌色压暗一档）
        theme::blend(theme::brand(), Color32::BLACK, 0.12)
    } else {
        theme::brand()
    };
    ui.painter().rect_filled(rect, 10.0, fill);
    let text_color = if enabled {
        theme::on_brand()
    } else {
        theme::text_faint()
    };
    if pending {
        let font = FontId::proportional(14.0);
        let label = ui.painter().layout_no_wrap(
            crate::i18n::tr_owned("own.common.submitting"),
            font,
            text_color,
        );
        let spinner = 14.0;
        let gap = 6.0;
        let total = spinner + gap + label.size().x;
        let left = rect.center().x - total * 0.5;
        let spinner_rect = Rect::from_center_size(
            Pos2::new(left + spinner * 0.5, rect.center().y),
            Vec2::splat(spinner),
        );
        // 灰底上的加载指示：深色主题用白色，浅色主题白点几乎看不见，改用品牌色
        let spinner_color = if theme::is_dark() {
            Color32::WHITE
        } else {
            theme::brand()
        };
        loaders::paint_indeterminate(ui, spinner_rect, spinner_color);
        ui.painter().galley(
            Pos2::new(left + spinner + gap, rect.center().y - label.size().y * 0.5),
            label,
            text_color,
        );
    } else {
        let label = crate::i18n::tr("Next", "Next");
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(14.0),
            text_color,
        );
    }
    if enabled && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    enabled && response.clicked()
}

/// 贴纸素材缺失时的兜底：手机图标 + 一行灰字。
fn art_fallback(ui: &Ui, rect: Rect) {
    icons::paint(
        ui,
        Icon::Smartphone,
        Rect::from_center_size(
            Pos2::new(rect.center().x, rect.center().y - 10.0),
            Vec2::splat(72.0),
        ),
        theme::text_faint(),
    );
    ui.painter().text(
        Pos2::new(rect.center().x, rect.center().y + 50.0),
        Align2::CENTER_CENTER,
        "动画素材缺失",
        FontId::proportional(12.0),
        theme::text_faint(),
    );
}

/// 首次进入页面时把焦点放到输入框（输入框 autofocus 由挂载后的点击/键入承担）。
fn autofocus_once(ui: &Ui, response: &egui::Response, key: &str) {
    let id = egui::Id::unique(key);
    let done = ui
        .ctx()
        .data_mut(|data| data.get_temp::<bool>(id))
        .unwrap_or(false);
    if !done {
        response.request_focus();
        ui.ctx().data_mut(|data| data.insert_temp(id, true));
    }
}

/// 单行文字在给定宽度下换行后的高度（用于内容列垂直居中）。
fn text_height(ui: &Ui, text: &str, size: f32, wrap: f32) -> f32 {
    ui.painter()
        .layout(
            text.to_owned(),
            FontId::proportional(size),
            theme::text_primary(),
            wrap,
        )
        .size()
        .y
}
