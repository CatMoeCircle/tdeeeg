//! AI 助手主页：输入框预览、输入模式选择与入口卡片。

use super::providers::{provider_editor, provider_pills};
use super::types::{right_text, BLUE, EMERALD, PURPLE, ROSE};
use crate::settings::Settings;
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit::{self as kit, PageOutcome};
use crate::ui::components::widgets;
use crate::ui::pages::settings_page::SettingsCommand;
use crate::ui::pages::settings_page::SettingsPage;
use eframe::egui::{
    self, Color32, CornerRadius, Margin, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

// ═══════════════════════════════════════════════════════════
// AI 助手主页
// ═══════════════════════════════════════════════════════════

pub fn ai_page(ui: &mut Ui, settings: &mut Settings) -> PageOutcome {
    let mut out = PageOutcome::default();
    let mut changed = false;
    let mut open: Option<SettingsPage> = None;
    let mut note: Option<String> = None;
    let mut commands: Vec<SettingsCommand> = Vec::new();
    settings.ai_extra.ensure_defaults();

    out.back = kit::page_scaffold(ui, "own.settings-misc.i_assistant", |ui| {
        ui.add_space(12.0);

        // ── 1. 聊天输入框（预览 + 二选一 + 互切按钮面板）──
        kit::section_header(ui, "own.common.chat_input");
        preview_card(
            ui,
            settings.ai_extra.input_ai,
            settings.ai_extra.switch_button,
        );
        ui.add_space(12.0);
        input_mode_cards(ui, &mut settings.ai_extra.input_ai, &mut changed);
        ui.add_space(8.0);
        ai_caption(
            ui,
            "own.settings-misc.preview_of_the_input_box_style_below_not_clickable",
        );
        ui.add_space(12.0);
        if kit::switch_card(
            ui,
            "own.common.show_switch_button",
            "own.settings-misc.show_a_chat_ai_button_in_the_regular_input_box_for_one_click_swi",
            &mut settings.ai_extra.switch_button,
            Vec2::new(38.0, 22.0),
        ) {
            changed = true;
        }
        ui.add_space(32.0);

        // ── 2. 会话总管理 ──
        kit::section_header(ui, "own.common.sessions");
        if entry_card(
            ui,
            Icon::MessagesSquare,
            PURPLE,
            "own.common.manage_all_sessions",
            "own.common.every_group_s_ai_sessions_rename_open_delete",
        ) {
            open = Some(SettingsPage::AiConversations);
        }
        ui.add_space(32.0);

        // ── 3. AI 工具 ──
        kit::section_header(ui, "own.common.tools_2");
        if entry_card(
            ui,
            Icon::Code,
            EMERALD,
            "PremiumPreviewAIEditor",
            "own.common.full_tool_list_toggles_approval_bypass_and_the_search_endpoint_a",
        ) {
            open = Some(SettingsPage::AiTools);
        }
        ui.add_space(12.0);
        if kit::switch_card(
            ui,
            "own.common.collapse_tool_calls_when_a_turn_ends",
            "own.common.while_the_ai_works_each_tool_call_appears_live_once_it_has_answe",
            &mut settings.ai_extra.collapse_tool_calls,
            Vec2::new(38.0, 22.0),
        ) {
            changed = true;
        }
        ui.add_space(32.0);

        // ── 4. 私聊 AI 接管 ──
        kit::section_header(ui, "own.common.private_chat_takeover");
        if entry_card(
            ui,
            Icon::Bot,
            ROSE,
            "own.common.private_chat_ai_takeover",
            "own.common.pick_private_chats_one_by_one_imitate_you_or_chat_as_an_ai",
        ) {
            open = Some(SettingsPage::AiTakeover);
        }
        ui.add_space(32.0);

        // ── 5. 供应商与模型：胶囊 + 就地编辑 ──
        kit::section_header(ui, "own.common.providers_and_models");
        ai_caption(
            ui,
            "own.common.add_ai_providers_and_their_model_lists_used_for_ai_translation",
        );
        ui.add_space(12.0);
        provider_pills(ui, &mut settings.ai_extra, &mut changed, &mut commands);
        ui.add_space(24.0);
        provider_editor(
            ui,
            &mut settings.ai_extra,
            &mut changed,
            &mut note,
            &mut commands,
        );
    });

    out.open = open;
    out.commands = commands;
    out.changed = changed;
    out.note = note;
    out
}

// ── AI 主页专用小部件（对照 Tailwind 尺寸）──────────────────

/// 12px 灰说明（text-xs text-gray-400，左对齐无额外缩进）。
pub(super) fn ai_caption(ui: &mut Ui, text: &str) {
    let width = ui.available_width();
    // 说明文字按可用宽度自动换行（长文案 / 窄屏不再溢到卡片外被裁掉）。
    let galley = widgets::wrap_galley(ui, text, 12.0, theme::text_faint(), width);
    let height = (galley.size().y + 2.0).max(18.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    widgets::paint_wrapped(
        ui,
        Pos2::new(rect.left(), rect.top() + 2.0),
        &galley,
        theme::text_faint(),
    );
}

/// 36 瓷片 + 标题/说明 + 右 chevron 的入口卡（rounded-2xl 玻璃卡 px-3 py-2.5）。
fn entry_card(ui: &mut Ui, icon: Icon, color: Color32, title: &str, desc: &str) -> bool {
    let width = ui.available_width();
    // 左侧 36 瓷片（12 边距 + 36）+ 12 间距，右侧给 chevron 留 36；标题与说明都自动换行，
    // 卡片高度随文案行数增长（长说明不再单行溢出到屏幕外）。
    let text_left_pad = 60.0;
    let text_max = (width - text_left_pad - 36.0).max(60.0);
    let title_g = widgets::wrap_galley(ui, title, 14.0, theme::text_primary(), text_max);
    let desc_g = widgets::wrap_galley(ui, desc, 12.0, theme::text_muted(), text_max);
    let text_h = title_g.size().y + 3.0 + desc_g.size().y;
    let height = (text_h + 20.0).max(56.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, 16.0, theme::glass_surface_active());
    } else {
        ui.painter().rect_filled(rect, 16.0, theme::glass_surface());
    }
    ui.painter().rect_stroke(
        rect,
        16.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let tile = Rect::from_center_size(
        Pos2::new(rect.left() + 12.0 + 18.0, rect.center().y),
        Vec2::splat(36.0),
    );
    ui.painter().rect_filled(
        tile,
        12.0,
        Color32::from_rgba_premultiplied(color.r(), color.g(), color.b(), 36),
    );
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(tile.center(), Vec2::splat(18.0)),
        color,
    );
    let x = tile.right() + 12.0;
    let top = rect.center().y - text_h * 0.5;
    widgets::paint_wrapped(ui, Pos2::new(x, top), &title_g, theme::text_primary());
    widgets::paint_wrapped(
        ui,
        Pos2::new(x, top + title_g.size().y + 3.0),
        &desc_g,
        theme::text_muted(),
    );
    icons::paint(
        ui,
        Icon::ChevronRight,
        Rect::from_center_size(
            Pos2::new(rect.right() - 20.0, rect.center().y),
            Vec2::splat(16.0),
        ),
        theme::text_faint(),
    );
    resp.clicked()
}

/// 预览卡：`rounded-xl border shadow-sm` 的描边卡
/// 顶栏 `px-4 py-2 bg-gray-100 dark:bg-gray-800 border-b`（左「预览」12 灰、右副标题 12 更淡），
/// 正文 `p-4 bg-gray-50 dark:bg-[#1c1c1c]`。
///
/// 正文里放的是**真的 AI 输入框组件**（样是）：
/// 几何 / 圆角 / 图标 / 底部工具条全部与聊天里那一个逐像素一致，设置页不再另画一条假输入条。
fn preview_card(ui: &mut Ui, ai: bool, switch_button: bool) {
    let header_h = 34.0;
    let p = egui::Frame::new()
        .fill(theme::card_bg())
        .stroke(Stroke::new(1.0, theme::divider()))
        .corner_radius(CornerRadius::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // ── 顶栏：px-4 py-2、bg-gray-100 / dark:bg-gray-800、底边 1px 分隔线 ──
            let (header, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), header_h), Sense::hover());
            ui.painter()
                .rect_filled(header, CornerRadius::same(0), theme::banner_bg());
            ui.painter().rect_filled(
                Rect::from_min_size(
                    Pos2::new(header.left(), header.bottom() - 1.0),
                    Vec2::new(header.width(), 1.0),
                ),
                0.0,
                theme::divider(),
            );
            widgets::text(
                ui,
                Pos2::new(header.left() + 16.0, header.center().y - 8.0),
                &crate::i18n::tr_owned("own.common.appearance_preview"),
                12.0,
                theme::text_muted(),
            );
            let subtitle = if ai {
                crate::i18n::tr_owned("own.common.aisettings_inputai")
            } else {
                crate::i18n::tr_owned("own.common.aisettings_inputmessage")
            };
            right_text(
                ui,
                header.right() - 16.0,
                header.center().y,
                &subtitle,
                12.0,
                theme::text_faint(),
            );
            // ── 正文：p-4、bg-gray-50 / dark:[#1c1c1c]、下圆角 ──
            egui::Frame::new()
                .fill(theme::settings_bg())
                .corner_radius(CornerRadius {
                    nw: 0,
                    ne: 0,
                    sw: 12,
                    se: 12,
                })
                .inner_margin(Margin::same(16))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if ai {
                        ai_input_preview(ui, switch_button);
                    } else {
                        message_bar_preview(ui, switch_button);
                    }
                });
        });
    // 描边画在最后：卡片底色 / 正文底色都不该盖住 1px 边线。
    ui.painter().rect_stroke(
        p.response.rect,
        CornerRadius::same(12),
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
}

/// 预览用的模板数据：
/// 示例供应商 + 示例模型 A/B/C，不读真实配置——没配供应商也能看到完整样子。
fn template_groups() -> Vec<crate::ui::components::ai_input::PromptGroup> {
    let provider = crate::i18n::tr_owned("own.common.sample_provider");
    let models = ["A", "B", "C"]
        .into_iter()
        .map(|letter| crate::ui::components::ai_input::PromptModel {
            id: format!("template-{letter}"),
            name: crate::i18n::tr_named("own.common.sample_model_n", &[("n", letter)]),
            thinks: true,
            image: true,
            levels: Vec::new(),
            values: Vec::new(),
        })
        .collect();
    vec![crate::ui::components::ai_input::PromptGroup {
        name: provider,
        icon: None,
        models,
    }]
}

/// 正文里的 AI 输入框预览：与聊天里同一个组件，`preview = true`。
fn ai_input_preview(ui: &mut Ui, switch_button: bool) {
    let config = crate::ui::components::ai_input::AiInputConfig {
        chat_id: 0,
        placeholder: crate::i18n::tr_owned("own.common.ask_anything"),
        busy: false,
        switch_button,
        quote: None,
        groups: template_groups(),
        selected_provider: 0,
        // 圆角跟随主题（`--pb-radius: var(--app-radius-xl)` 的下限值）。
        radius: 0.0,
        joined_top: false,
        // 预览传 `default-effort="high"`：预览停在最高档，方便看清刻度。
        default_effort: Some("high".to_string()),
        preview: true,
    };
    crate::ui::components::ai_input::preview(ui, ui.scope_id().with("ai_input_preview"), &config);
}

/// 普通消息输入框预览：
/// 半透明表面色 + 描边 + 44 高的两侧图标位。纯展示，没有任何交互。
fn message_bar_preview(ui: &mut Ui, switch_button: bool) {
    let bar_h = 44.0;
    let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), bar_h), Sense::hover());
    let radius = bar_h * 0.5;
    ui.painter()
        .rect_filled(bar, radius, theme::composer_surface());
    ui.painter().rect_stroke(
        bar,
        radius,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let cy = bar.center().y;
    icons::paint(
        ui,
        Icon::Plus,
        Rect::from_center_size(Pos2::new(bar.left() + 22.0, cy), Vec2::splat(20.0)),
        theme::text_muted(),
    );
    widgets::text(
        ui,
        Pos2::new(bar.left() + 44.0, cy - 9.0),
        &crate::i18n::tr_owned("own.ai_settings.messages"),
        14.0,
        theme::text_faint(),
    );
    let mut right = bar.right() - 22.0;
    icons::paint(
        ui,
        Icon::Send,
        Rect::from_center_size(Pos2::new(right, cy), Vec2::splat(20.0)),
        theme::text_muted(),
    );
    right -= 40.0;
    icons::paint(
        ui,
        Icon::Smile,
        Rect::from_center_size(Pos2::new(right, cy), Vec2::splat(20.0)),
        theme::text_muted(),
    );
    if switch_button {
        right -= 40.0;
        icons::paint(
            ui,
            Icon::Sparkles,
            Rect::from_center_size(Pos2::new(right, cy), Vec2::splat(20.0)),
            theme::brand(),
        );
    }
}
fn input_mode_cards(ui: &mut Ui, input_ai: &mut bool, changed: &mut bool) {
    let gap = 12.0;
    let width = ui.available_width();
    let w = ((width - gap) * 0.5).max(120.0);
    let options: [(&str, &str, Icon, Color32); 2] = [
        (
            "own.common.message_input",
            "own.common.send_messages_attachments_emoji",
            Icon::MessageSquare,
            BLUE,
        ),
        (
            "own.common.ai_input",
            "own.legacy.ask_with_a_model_ai_can_read_the_chat_and_send_messages_for_you",
            Icon::Sparkles,
            PURPLE,
        ),
    ];
    // 卡片宽度定了先排版：图标 36 + 左 12 + 间距 12 = 60；选中态右侧给勾留 28，未选中留 12。
    // 标题与说明（完整文案，不再按字数截断）都自动换行，卡片高度取两张里最高的。
    let mut card_h = 56.0_f32;
    let mut galleys = Vec::with_capacity(options.len());
    for (i, (title, desc, _, _)) in options.iter().enumerate() {
        let text_max = (w - 60.0 - if *input_ai == (i == 1) { 28.0 } else { 12.0 }).max(40.0);
        let title_g = widgets::wrap_galley(ui, title, 14.0, theme::text_primary(), text_max);
        let desc_g = widgets::wrap_galley(ui, desc, 11.5, theme::text_muted(), text_max);
        let text_h = title_g.size().y + 3.0 + desc_g.size().y;
        card_h = card_h.max(text_h + 20.0);
        galleys.push((title_g, desc_g));
    }
    let (row, _) = ui.allocate_exact_size(Vec2::new(width, card_h), Sense::hover());
    for (i, ((_, _, icon, color), (title_g, desc_g))) in
        options.into_iter().zip(galleys).enumerate()
    {
        let rect = Rect::from_min_size(
            Pos2::new(row.left() + i as f32 * (w + gap), row.top()),
            Vec2::new(w, card_h),
        );
        let selected = *input_ai == (i == 1);
        let resp = ui.interact(
            rect,
            ui.scope_id().with(("ai_input_mode", i)),
            Sense::click(),
        );
        if selected {
            ui.painter().rect_filled(rect, 16.0, theme::brand_soft());
            ui.painter().rect_stroke(
                rect,
                16.0,
                Stroke::new(1.5, theme::brand()),
                StrokeKind::Inside,
            );
        } else {
            ui.painter().rect_filled(rect, 16.0, theme::glass_surface());
            ui.painter().rect_stroke(
                rect,
                16.0,
                Stroke::new(1.0, theme::divider()),
                StrokeKind::Inside,
            );
        }
        let tile = Rect::from_center_size(
            Pos2::new(rect.left() + 12.0 + 18.0, rect.center().y),
            Vec2::splat(36.0),
        );
        if selected {
            ui.painter().rect_filled(tile, 12.0, theme::brand());
            icons::paint(
                ui,
                icon,
                Rect::from_center_size(tile.center(), Vec2::splat(18.0)),
                theme::on_brand(),
            );
        } else {
            ui.painter().rect_filled(
                tile,
                12.0,
                Color32::from_rgba_premultiplied(color.r(), color.g(), color.b(), 36),
            );
            icons::paint(
                ui,
                icon,
                Rect::from_center_size(tile.center(), Vec2::splat(18.0)),
                color,
            );
        }
        let x = tile.right() + 12.0;
        let text_h = title_g.size().y + 3.0 + desc_g.size().y;
        let top = rect.center().y - text_h * 0.5;
        widgets::paint_wrapped(ui, Pos2::new(x, top), &title_g, theme::text_primary());
        widgets::paint_wrapped(
            ui,
            Pos2::new(x, top + title_g.size().y + 3.0),
            &desc_g,
            theme::text_muted(),
        );
        if selected {
            icons::paint(
                ui,
                Icon::Check,
                Rect::from_center_size(
                    Pos2::new(rect.right() - 16.0, rect.center().y),
                    Vec2::splat(15.0),
                ),
                theme::brand(),
            );
        }
        if resp.clicked() && !selected {
            *input_ai = i == 1;
            *changed = true;
        }
    }
}
