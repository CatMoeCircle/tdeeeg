//! miniapp：Mini App 前景层（安全确认 / 外链确认 / 关闭确认 / 网页内弹窗 / ⋯ 更多菜单）。
//!
//! 契约见 docs/ui-action-contract.md：本模块只做只读数据快照 + egui 绘制 + 动作输出。
//! 窗口生命周期、状态机、TDLib 请求、确认后的业务处理都留在 `src/app/miniapp_app.rs`。

use eframe::egui::{self, Align2, Color32, FontId, Id, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::miniapp::ThemePalette;
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit as kit;

/// 更多菜单里可执行的动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoreAction {
    /// 页面声明了 settings 按钮时才有：发 settings_button_pressed。
    Settings,
    /// 重新加载页面（location.reload）。
    Reload,
    /// 用系统浏览器打开当前 URL。
    OpenInBrowser,
    /// 复制当前 URL。
    CopyLink,
}

/// 安全模式确认弹窗（打开前）的数据快照。
#[derive(Clone, Debug)]
pub struct ConsentPrompt {
    pub token: u64,
    pub title: String,
    pub url: String,
}

/// 外部链接确认弹窗（页面里的 https 外链）的数据快照。
#[derive(Clone, Debug)]
pub struct ExternalPrompt {
    pub url: String,
}

/// app 声明 need_confirmation 时的关闭确认数据。
#[derive(Clone, Copy, Debug)]
pub struct ClosePrompt {
    pub launch_id: i64,
}

/// 网页内弹窗（web_app_open_popup）里的一个按钮。
#[derive(Clone, Debug)]
pub struct PopupButton {
    pub id: String,
    pub kind: String,
    pub text: String,
}

/// Mini App 弹出的网页内弹窗（web_app_open_popup）的数据快照。
#[derive(Clone, Debug)]
pub struct PopupPrompt {
    pub launch_id: i64,
    pub title: String,
    pub message: String,
    pub buttons: Vec<PopupButton>,
}

/// 前景层只读数据快照：全部借用 App 持有的状态，组件不持有 App。
pub struct MiniAppData<'a> {
    pub consent: Option<&'a ConsentPrompt>,
    pub external: Option<&'a ExternalPrompt>,
    pub close: Option<&'a ClosePrompt>,
    pub popup: Option<&'a PopupPrompt>,
}

/// 用户动作：组件唯一的输出方式（业务一律回到 App 分发）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MiniAppAction {
    /// 安全确认：取消（token 交回 manager.cancel_open）。
    ConsentCancel { token: u64 },
    /// 安全确认：打开（token 交回 manager.confirm_open）。
    ConsentConfirm { token: u64 },
    /// 网页内弹窗关闭；button_id = None 表示点遮罩关闭（回空 payload）。
    PopupClosed {
        launch_id: i64,
        button_id: Option<String>,
    },
    /// 外链确认：交给系统浏览器。
    OpenExternal { url: String },
    /// 外链确认弹窗取消 / 点遮罩。
    ExternalDismissed,
    /// 关闭确认：同意关闭。
    CloseConfirmed { launch_id: i64 },
    /// 关闭确认：取消 / 点遮罩。
    CloseDismissed,
    /// ⋯ 更多菜单选中一项。
    MoreMenu { launch_id: i64, action: MoreAction },
}

/// 更多菜单的纯 UI 状态（展开帧数 / 焦点 / 本帧选中项）。
///
/// 菜单画在独立 popup viewport 里，回调是 `'static`，所以 App 把这份状态放进
/// `Arc<Mutex<MoreShell>>` 与回调共享；其余前景层不持有它。
#[derive(Clone, Debug, Default)]
pub struct MiniAppUiState {
    /// 已经画过的帧数（创建后头几帧窗口还没拿到焦点）。
    pub frames: u32,
    /// 菜单窗口是否曾经拿到过焦点（拿到过之后失焦才算「点了别处」）。
    pub had_focus: bool,
    /// 本帧选中的菜单项（App 读取后分发）。
    pub chosen: Option<MoreAction>,
    /// 是否需要收起菜单。
    pub close: bool,
}

/// 更多菜单的只读数据快照。
pub struct MoreMenuData<'a> {
    pub palette: ThemePalette,
    pub dark: bool,
    pub items: &'a [(MoreAction, String, Icon)],
}

/// 更多菜单的条目（文案 / 图标 / i18n key 与改造前完全一致）。
pub fn more_menu_items(settings_visible: bool) -> Vec<(MoreAction, String, Icon)> {
    let mut items: Vec<(MoreAction, String, Icon)> = Vec::new();
    if settings_visible {
        items.push((
            MoreAction::Settings,
            crate::i18n::tr("BotWebViewSettings", "Settings"),
            Icon::Settings,
        ));
    }
    items.push((
        MoreAction::Reload,
        crate::i18n::tr("BotWebViewReloadPage", "刷新页面"),
        Icon::RefreshCw,
    ));
    items.push((
        MoreAction::OpenInBrowser,
        crate::i18n::tr_owned("own.settings-misc.open_in_browser"),
        Icon::ExternalLink,
    ));
    items.push((
        MoreAction::CopyLink,
        crate::i18n::tr_owned("FragmentUsernameCopy"),
        Icon::Copy,
    ));
    items
}

/// 画更多菜单（独立 popup viewport 的根 Ui），并把选中 / 收起写回 state。
pub fn show_more_menu(ui: &mut Ui, state: &mut MiniAppUiState, data: &MoreMenuData<'_>) {
    let ctx = ui.ctx();
    let rect = ctx.content_rect();
    let focused = ctx.input(|input| input.viewport().focused.unwrap_or(true));
    let esc = ctx.input(|input| input.key_pressed(egui::Key::Escape));
    let close_requested = ctx.input(|input| input.viewport().close_requested());

    state.frames = state.frames.saturating_add(1);
    if focused {
        state.had_focus = true;
    }
    let settled = state.had_focus && state.frames > 3;
    // 只有「曾经拿到过焦点」之后再失焦才算用户点了别处；创建头几帧不算。
    if esc || close_requested || (!focused && settled) {
        state.close = true;
    }

    let to_rgb = |color: u32| {
        Color32::from_rgb(
            ((color >> 16) & 0xff) as u8,
            ((color >> 8) & 0xff) as u8,
            (color & 0xff) as u8,
        )
    };
    let card_bg = to_rgb(data.palette.section_background);
    let fg = to_rgb(data.palette.text);
    let border = to_rgb(data.palette.section_separator);
    let hover = if data.dark {
        Color32::from_white_alpha(16)
    } else {
        Color32::from_black_alpha(12)
    };
    let painter = ui.painter().clone();
    painter.rect_filled(rect, 6.0, card_bg);
    painter.rect_stroke(
        rect.shrink(0.5),
        6.0,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    let mut y = rect.top() + 4.0;
    for (index, (action, label, icon)) in data.items.iter().enumerate() {
        let row = Rect::from_min_size(
            egui::pos2(rect.left() + 4.0, y),
            egui::vec2(rect.width() - 8.0, 36.0),
        );
        let response = ui.interact(
            row,
            Id::unique(("miniapp_more_item", index)),
            Sense::click(),
        );
        if response.hovered() {
            painter.rect_filled(row, 6.0, hover);
        }
        let icon_rect = Rect::from_min_size(
            egui::pos2(row.left() + 10.0, row.center().y - 9.0),
            Vec2::splat(18.0),
        );
        icons::paint(ui, *icon, icon_rect, fg);
        painter.text(
            egui::pos2(row.left() + 38.0, row.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(14.0),
            fg,
        );
        if response.clicked() {
            state.chosen = Some(*action);
            state.close = true;
        }
        y += 36.0;
    }
}

/// 画全部前景层（顺序与改造前一致：安全确认 → 外链确认 → 关闭确认 → 网页内弹窗）。
pub fn show(ctx: &egui::Context, data: &MiniAppData<'_>) -> Vec<MiniAppAction> {
    let mut actions = Vec::new();
    if let Some(prompt) = data.consent {
        if let Some(action) = consent_prompt(ctx, prompt) {
            actions.push(action);
        }
    }
    if let Some(prompt) = data.external {
        if let Some(action) = external_prompt(ctx, prompt) {
            actions.push(action);
        }
    }
    if let Some(prompt) = data.close {
        if let Some(action) = close_prompt(ctx, prompt) {
            actions.push(action);
        }
    }
    if let Some(prompt) = data.popup {
        if let Some(action) = popup_prompt(ctx, prompt) {
            actions.push(action);
        }
    }
    actions
}

fn consent_prompt(ctx: &egui::Context, prompt: &ConsentPrompt) -> Option<MiniAppAction> {
    let mut confirm = false;
    let mut cancel = false;
    let outcome = kit::modal_dialog_spec(
        ctx,
        kit::ModalSpec::new("miniapp_consent", "own.common.open_mini_app", 360.0),
        |ui| {
            ui.label(format!(
                "{}\n{}",
                crate::i18n::tr_owned("own.settings-misc.safe_mode_is_on_you_need_to_confirm_every_time_a_mini_app_opens"),
                prompt.title
            ));
            if !prompt.url.is_empty() {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(url_host(&prompt.url))
                        .small()
                        .color(theme::text_muted()),
                );
            }
        },
        Some(|ui: &mut Ui| -> kit::ModalChoice {
            if kit::button(ui, &crate::i18n::tr("Open", "BotOpen"), true) {
                confirm = true;
            }
            if kit::button(ui, &crate::i18n::tr("Cancel", "Cancel"), false) {
                cancel = true;
            }
            kit::ModalChoice::None
        }),
    );
    // 点遮罩 / Esc / 标题栏 × 都等同「取消」（与原 backdrop 语义一致）。
    if outcome.closed {
        cancel = true;
    }
    if cancel {
        return Some(MiniAppAction::ConsentCancel {
            token: prompt.token,
        });
    }
    if confirm {
        return Some(MiniAppAction::ConsentConfirm {
            token: prompt.token,
        });
    }
    None
}

fn external_prompt(ctx: &egui::Context, prompt: &ExternalPrompt) -> Option<MiniAppAction> {
    let mut confirm = false;
    let mut cancel = false;
    let outcome = kit::modal_dialog_spec(
        ctx,
        kit::ModalSpec::new("miniapp_external", "在浏览器中打开链接？", 380.0),
        |ui| {
            ui.label(crate::i18n::tr_owned(
                "own.settings-misc.this_mini_app_wants_to_open_an_external_page_it_will_be_opened_i",
            ));
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(&prompt.url)
                    .small()
                    .color(theme::text_muted()),
            );
        },
        Some(|ui: &mut Ui| -> kit::ModalChoice {
            if kit::button(ui, &crate::i18n::tr("Open", "BotOpen"), true) {
                confirm = true;
            }
            if kit::button(ui, &crate::i18n::tr("Cancel", "Cancel"), false) {
                cancel = true;
            }
            kit::ModalChoice::None
        }),
    );
    if outcome.closed {
        cancel = true;
    }
    if confirm {
        return Some(MiniAppAction::OpenExternal {
            url: prompt.url.clone(),
        });
    }
    if cancel {
        return Some(MiniAppAction::ExternalDismissed);
    }
    None
}

fn close_prompt(ctx: &egui::Context, prompt: &ClosePrompt) -> Option<MiniAppAction> {
    let mut confirm = false;
    let mut cancel = false;
    let outcome = kit::modal_dialog_spec(
        ctx,
        kit::ModalSpec::new("miniapp_close_confirm", "关闭 Mini App？", 340.0),
        |ui| {
            ui.label(crate::i18n::tr_owned(
                "own.settings-misc.this_mini_app_asks_for_confirmation_before_it_closes",
            ));
        },
        Some(|ui: &mut Ui| -> kit::ModalChoice {
            if kit::button(ui, &crate::i18n::tr("Close", "Close"), true) {
                confirm = true;
            }
            if kit::button(ui, &crate::i18n::tr("Cancel", "Cancel"), false) {
                cancel = true;
            }
            kit::ModalChoice::None
        }),
    );
    if outcome.closed {
        cancel = true;
    }
    if confirm {
        return Some(MiniAppAction::CloseConfirmed {
            launch_id: prompt.launch_id,
        });
    }
    if cancel {
        return Some(MiniAppAction::CloseDismissed);
    }
    None
}

fn popup_prompt(ctx: &egui::Context, prompt: &PopupPrompt) -> Option<MiniAppAction> {
    let mut chosen: Option<Option<String>> = None;
    let outcome = kit::modal_dialog_spec(
        ctx,
        kit::ModalSpec::new("miniapp_popup", prompt.title.as_str(), 360.0),
        |ui| {
            ui.label(&prompt.message);
        },
        Some(|ui: &mut Ui| -> kit::ModalChoice {
            // kit 的 footer 是 right_to_left 布局（先画的在右边）：倒序遍历，
            // 按文档顺序排列按钮（第一颗在最左）。
            for button in prompt.buttons.iter().rev() {
                let label = popup_button_label(button);
                let primary = button.kind == "default" || button.kind == "ok";
                if kit::button(ui, &label, primary) {
                    chosen = Some(Some(button.id.clone()));
                }
            }
            kit::ModalChoice::None
        }),
    );
    if outcome.closed && chosen.is_none() {
        chosen = Some(None);
    }
    chosen.map(|button_id| MiniAppAction::PopupClosed {
        launch_id: prompt.launch_id,
        button_id,
    })
}

/// 文档按钮文案：ok / close / cancel 型按钮用本地化固定文案（替换）。
fn popup_button_label(button: &PopupButton) -> String {
    match button.kind.as_str() {
        "ok" if button.text.trim().is_empty() => "OK".to_owned(),
        "close" if button.text.trim().is_empty() => "Close".to_owned(),
        "cancel" if button.text.trim().is_empty() => "Cancel".to_owned(),
        _ => button.text.clone(),
    }
}

/// 只显示 host：用户可见的提示 / 日志里不打印完整 URL（可能带认证参数）。
pub fn url_host(url: &str) -> String {
    crate::miniapp::MiniAppUrl::parse(url)
        .map(|parsed| parsed.origin().host)
        .unwrap_or_else(|_| "（无效链接）".to_owned())
}
