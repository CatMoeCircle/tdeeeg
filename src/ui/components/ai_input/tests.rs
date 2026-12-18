//! AI 输入框单测：token 解析、菜单与模型切换、发送负载、几何与形变。

use super::config::AiInputConfig;
use super::menu::{list_height, menu_rect, parse_token, row_height, row_top};
use super::paint::{morph_icon_pieces, morph_icon_points, send_icon_half_stroke};
use super::slider::{slider_fill_width, slider_index};
use super::state::AiInputState;
use super::types::{
    ai_mode_active, composer_config, composer_requests, set_ai_mode, thinks, AiComposerRequest,
    AiInputAction, AiInputMenu, AiInputRow, PromptGroup, PromptModel, PromptSend, TokenKind,
};
use super::{
    COMPOSER_OUTER_V, DEFAULT_COMPOSER_HEIGHT, HEADER_H, MENU_GAP, MENU_PAD, MODEL_MENU_W, ROW_H,
    SEND_ICON, SLIDER_EDGE, SLIDER_H, SLIDER_W,
};
use crate::settings::ai::{AiExtra, AiModelEntry, AiProviderEntry};
use eframe::egui::{Pos2, Rect, Vec2};

fn model(id: &str, name: &str, thinks: bool, image: bool) -> PromptModel {
    PromptModel {
        id: id.to_owned(),
        name: name.to_owned(),
        thinks,
        image,
        levels: Vec::new(),
        values: Vec::new(),
    }
}

fn groups() -> Vec<PromptGroup> {
    vec![
        PromptGroup {
            name: "OpenAI".to_owned(),
            icon: None,
            models: vec![
                model("gpt-4.1", "GPT-4.1", true, true),
                model("gpt-4o-mini", "GPT-4o mini", false, true),
            ],
        },
        PromptGroup {
            name: "Local".to_owned(),
            icon: None,
            models: vec![model("qwen", "Qwen", true, false)],
        },
    ]
}

fn config() -> AiInputConfig {
    AiInputConfig::new(7, groups(), 0)
}

fn row(key: &str, header: bool) -> AiInputRow {
    AiInputRow {
        key: key.to_owned(),
        name: key.to_owned(),
        desc: String::new(),
        header,
        nested: false,
        disabled: false,
        attach: false,
        icon: None,
        tag: None,
    }
}

#[test]
fn token_parser_tracks_utf8_offsets_and_rejects_embedded_markers() {
    let token = parse_token("你好 @图片").unwrap();
    assert_eq!(token.kind, TokenKind::At);
    assert_eq!(token.query, "图片");
    assert_eq!(&"你好 @图片"[token.start..], "@图片");
    assert_eq!(parse_token("/sum").unwrap().query, "sum");
    assert!(parse_token("@a b").is_none());
    assert!(parse_token("mail@example.com").is_none());
    assert!(parse_token("@a/b").is_none());
}

#[test]
fn chat_change_clears_draft_attachments_quote_and_menus() {
    let mut state = AiInputState::new();
    let mut cfg = config();
    state.sync(&cfg);
    state.set_text("draft");
    state.add_attachment("C:/a.png");
    state.set_quote(Some("Alice".to_owned()));
    state.toggle_menu(AiInputMenu::Models);
    cfg.chat_id = 8;
    state.sync(&cfg);
    assert!(state.text.is_empty());
    assert!(state.attachments.is_empty());
    assert!(state.quote.is_none());
    assert_eq!(state.open_menu(), None);
}

#[test]
fn menus_are_exclusive_and_dismissal_survives_until_text_changes() {
    let mut state = AiInputState::new();
    state.sync(&config());
    state.set_text("@");
    assert_eq!(state.open_menu(), Some(AiInputMenu::Sources));
    state.toggle_menu(AiInputMenu::Models);
    assert_eq!(state.open_menu(), Some(AiInputMenu::Models));
    state.dismiss();
    assert_eq!(state.open_menu(), None);
    state.set_text("@q");
    assert_eq!(state.open_menu(), Some(AiInputMenu::Sources));
}

#[test]
fn model_selection_resets_effort_to_medium() {
    let mut state = AiInputState::new();
    state.sync(&config());
    assert_eq!(state.effort_label(), "medium");
    state.set_effort(0);
    assert_eq!(state.effort_value(), "none");
    state.select_model(0, 1);
    assert!(!state.can_think());
    state.select_model(1, 0);
    assert_eq!(state.current_row_key(), "m:1/0");
    assert_eq!(state.effort_label(), "medium");
}

#[test]
fn send_payload_contains_context_and_clears_composer() {
    let mut state = AiInputState::new();
    state.sync(&config());
    state.set_text("  /summarize 最近的消息  ");
    state.add_attachment("C:/tmp/image.png");
    state.set_quote(Some("Alice".to_owned()));
    let payload = state.take_send_payload().unwrap();
    assert_eq!(payload.text, "/summarize 最近的消息");
    assert_eq!(payload.attachments, vec!["C:/tmp/image.png"]);
    assert_eq!(payload.provider, "OpenAI");
    assert_eq!(payload.model, "GPT-4.1");
    assert_eq!(payload.model_key, "m:0/0");
    assert_eq!(payload.effort_level, "medium");
    assert_eq!(payload.effort_value, "medium");
    assert_eq!(payload.command.as_deref(), Some("summarize"));
    assert!(state.text.is_empty());
    assert!(state.attachments.is_empty());
    assert!(state.quote.is_none());
}

#[test]
fn busy_and_empty_submissions_do_not_create_payloads() {
    let mut state = AiInputState::new();
    let mut cfg = config();
    state.sync(&cfg);
    assert!(state.take_send_payload().is_none());
    state.set_text("hello");
    cfg.busy = true;
    state.sync(&cfg);
    assert!(state.take_send_payload().is_none());
    assert_eq!(state.text(), "hello");
}

#[test]
fn attachments_are_deduplicated_and_removable() {
    let mut state = AiInputState::new();
    state.add_attachment("a.png");
    state.add_attachment("a.png");
    state.add_attachment("");
    assert_eq!(state.attachments().len(), 1);
    assert_eq!(state.attachments()[0], "a.png");
    state.remove_attachment(9);
    assert_eq!(state.attachments().len(), 1);
    state.remove_attachment(0);
    assert!(state.attachments().is_empty());
}

#[test]
fn keyboard_navigation_wraps_pickable_model_rows() {
    let mut state = AiInputState::new();
    state.sync(&config());
    state.toggle_menu(AiInputMenu::Models);
    assert_eq!(state.active_key, "m:0/0");
    state.move_active(-1);
    assert_eq!(state.active_key, "m:1/0");
    state.move_active(1);
    assert_eq!(state.active_key, "m:0/0");
    state.move_active(1);
    assert_eq!(state.active_key, "m:0/1");
}

#[test]
fn image_availability_and_effort_bounds_follow_current_model() {
    let mut state = AiInputState::new();
    state.sync(&config());
    assert!(state.can_see_images());
    state.select_model(1, 0);
    assert!(!state.can_see_images());
    state.set_effort(usize::MAX);
    assert_eq!(state.effort_value(), "high");
    state.set_effort(0);
    assert_eq!(state.effort_value(), "none");
    state.select_model(0, 1);
    assert!(!state.can_think());
    assert!(state.effort_label().is_empty());
}

#[test]
fn row_geometry_accounts_for_provider_headers() {
    let rows = vec![row("g:0", true), row("m:0/0", false), row("m:0/1", false)];
    assert_eq!(row_height(&rows[0]), HEADER_H);
    assert_eq!(row_top(&rows, 0), MENU_PAD);
    assert_eq!(row_top(&rows, 1), MENU_PAD + HEADER_H);
    assert_eq!(row_top(&rows, 2), MENU_PAD + HEADER_H + ROW_H);
    assert_eq!(list_height(&rows), MENU_PAD * 2.0 + HEADER_H + ROW_H * 2.0);
}

#[test]
fn menu_geometry_floats_above_card_and_clamps_to_viewport() {
    let viewport = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
    let bar = Rect::from_min_size(Pos2::new(100.0, 500.0), Vec2::new(400.0, 80.0));
    let rows = vec![row("g:0", true), row("m:0/0", false)];
    let panel = menu_rect(bar, AiInputMenu::Models, &rows, viewport);
    assert_eq!(panel.width(), MODEL_MENU_W);
    assert_eq!(panel.left(), bar.left());
    assert_eq!(panel.bottom(), bar.top() - MENU_GAP);

    let top_bar = Rect::from_min_size(Pos2::new(100.0, 2.0), Vec2::new(400.0, 80.0));
    let fallback = menu_rect(top_bar, AiInputMenu::Models, &rows, viewport);
    assert!(fallback.top() >= viewport.top() + 8.0);
    assert!(fallback.bottom() <= viewport.bottom() - 8.0);
}

#[test]
fn slider_geometry_rounds_to_nearest_level_and_clamps() {
    let rect = Rect::from_min_size(Pos2::new(20.0, 10.0), Vec2::new(SLIDER_W, SLIDER_H));
    assert_eq!(slider_index(rect.left(), rect, 5), 0);
    assert_eq!(slider_index(rect.right(), rect, 5), 4);
    assert_eq!(slider_index(rect.center().x, rect, 5), 2);
    assert_eq!(slider_index(-100.0, rect, 5), 0);
    assert_eq!(slider_index(999.0, rect, 5), 4);
    assert_eq!(slider_fill_width(0.0, 5), SLIDER_EDGE + 7.0);
    assert_eq!(slider_fill_width(4.0, 5), SLIDER_W);
}

#[test]
fn send_morph_interpolates_arrow_and_square() {
    let arrow = morph_icon_points(0.0, 1.0, 1.0);
    let square = morph_icon_points(1.0, 1.0, -1.0);
    assert_eq!(arrow[0], Pos2::new(0.0, -7.5));
    assert!(square[0].x.abs() < 0.0001);
    assert!((square[0].y + 6.0).abs() < 0.0001);
    for point in morph_icon_points(0.5, 1.0, 1.0) {
        assert!(point.x.is_finite());
        assert!(point.y.is_finite());
    }
}

/// 发送 / 停止图标必须按 SVG 的规格画：16pt + `stroke-width=2`。
///
/// `viewBox="0 0 24 24"`、`fill + stroke 2`、`stroke-linejoin: round`。egui 侧的描边半宽
/// = 2 * (16/24) / 2 = 0.6667pt；箭头杆宽 9.75 - 5.5 = 4.25 用户单位 + 两侧描边 2
/// 扇形三角化抹平，与 不符。
#[test]
fn send_icon_matches_web_svg_stroke_spec() {
    // 图标多边形的缩放：viewBox 24 → 16pt。
    let icon_scale = SEND_ICON / 24.0;
    assert_eq!(SEND_ICON, 16.0);
    // 描边半宽（未按下时 press = 1.0）= 2 * 0.5 * 16/24 ≈ 0.6667pt。
    let half = send_icon_half_stroke(1.0);
    assert!((half - 2.0 / 24.0 * 16.0 * 0.5).abs() < 0.005);
    // 竖杆由 4.25 用户单位加粗到 6.25（≈4.167pt），正是 「填充 + 居中描边 2」的粗细。
    let shaft_pt = 4.25 * icon_scale + 2.0 * half;
    assert!((shaft_pt - 4.1667).abs() < 0.01);
}

/// 三块图标多边形必须都**凸**（epaint 的填充只支持凸多边形，凹多边形会被扇形三角化
#[test]
fn send_icon_pieces_are_convex_at_both_morph_ends() {
    for t in [0.0, 0.25, 0.5, 0.75, 1.0] {
        for direction in [-1.0, 1.0] {
            let pieces = morph_icon_pieces(t, 16.0 / 24.0, direction);
            for piece in &pieces {
                assert!(piece.len() >= 3);
                assert!(
                    is_convex(piece),
                    "t={t} direction={direction} piece={piece:?} 不是凸多边形"
                );
            }
        }
    }
    // 三块的并集必须覆盖整条 7 点路径（每个顶点至少出现在一块里）。
    let points = morph_icon_points(0.0, 1.0, 1.0);
    let pieces = morph_icon_pieces(0.0, 1.0, 1.0);
    for point in &points {
        assert!(
            pieces.iter().any(|piece| piece.contains(point)),
            "顶点 {point:?} 没有落在任何一块里"
        );
    }
}

/// 叉积同号 = 凸多边形（允许共线点）。
fn is_convex(points: &[Pos2]) -> bool {
    let mut sign = 0.0_f32;
    for i in 0..points.len() {
        let a = points[i];
        let b = points[(i + 1) % points.len()];
        let c = points[(i + 2) % points.len()];
        let cross = (b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x);
        if cross.abs() < 1e-4 {
            continue;
        }
        if sign == 0.0 {
            sign = cross;
        } else if sign * cross < 0.0 {
            return false;
        }
    }
    true
}

#[test]
fn thinking_detection_matches_configured_and_known_non_reasoning_models() {
    assert!(thinks("o3", false, &[]));
    assert!(!thinks("text-embedding-3-small", false, &[]));
    assert!(!thinks("gpt-4o", false, &[]));
    assert!(thinks("gpt-4o", true, &[]));
    assert!(thinks("custom", false, &["minimal".to_owned()]));
}

#[test]
fn ai_mode_helper_round_trips_through_settings() {
    let mut extra = AiExtra::default();
    if std::env::var_os("TD_AI_INPUT").is_none() {
        assert!(!ai_mode_active(&extra));
    }
    set_ai_mode(&mut extra, true);
    assert!(ai_mode_active(&extra));
    assert!(extra.input_ai);
    set_ai_mode(&mut extra, false);
    if std::env::var_os("TD_AI_INPUT").is_none() {
        assert!(!ai_mode_active(&extra));
    }
    assert!(!extra.input_ai);
}

#[test]
fn composer_config_reads_provider_groups_and_switches() {
    let mut extra = AiExtra::default();
    let mut provider = AiProviderEntry::default();
    provider.name = "OpenAI".to_owned();
    provider.models.push(AiModelEntry::new("gpt-4.1"));
    extra.providers.push(provider);
    extra.switch_button = true;
    extra.selected_provider = 0;

    let cfg = composer_config(&extra, 42, Some("Alice".to_owned()));
    assert_eq!(cfg.chat_id, 42);
    assert!(cfg.switch_button);
    assert!(!cfg.busy);
    assert_eq!(cfg.quote.as_deref(), Some("Alice"));
    assert_eq!(cfg.groups.len(), 1);
    assert_eq!(cfg.groups[0].name, "OpenAI");
    assert_eq!(cfg.groups[0].models[0].id, "gpt-4.1");
    assert_eq!(cfg.selected_provider, 0);
    assert_eq!(composer_config(&extra, 0, None).chat_id, 0);
    assert!(composer_config(&extra, 0, None).quote.is_none());
}

/// 设置页预览：`config.preview` 只影响交互，不影响几何；初始档位按
/// `default-effort="high"` 取（而不是永远 medium）。
#[test]
fn preview_config_sets_initial_effort_without_touching_geometry() {
    let mut cfg = config();
    cfg.preview = true;
    cfg.default_effort = Some("high".to_owned());
    let mut state = AiInputState::new();
    state.sync(&cfg);
    assert_eq!(state.effort_label(), "high");
    // 预览里菜单永远不弹（inert 容器）：sync 每帧把 token 菜单关掉。
    state.set_text("@");
    assert_eq!(state.open_menu(), Some(AiInputMenu::Sources));
    state.sync(&cfg);
    assert_eq!(state.open_menu(), None);
    // 有 busy 时形变到停止方块（发送箭头 ↔ 停止方块两套图标都走同一份路径）。
    cfg.busy = true;
    state.sync(&cfg);
    assert!(state.armed());
    cfg.busy = false;
    state.set_text("");
    state.sync(&cfg);
    assert!(!state.armed());
    // 圆角：0 = 走组件默认。
    assert_eq!(cfg.radius, 0.0);
}

#[test]
fn composer_requests_map_every_action_without_host_state() {
    let send = PromptSend {
        text: "hi".to_owned(),
        attachments: vec!["a.png".to_owned()],
        provider: "P".to_owned(),
        model: "M".to_owned(),
        model_key: "m:0/0".to_owned(),
        effort_level: "medium".to_owned(),
        effort_value: "medium".to_owned(),
        command: None,
    };
    let requests = composer_requests(vec![
        AiInputAction::Send(send.clone()),
        AiInputAction::Stop,
        AiInputAction::Attach,
        AiInputAction::SwitchMessage,
        AiInputAction::Conversations,
        AiInputAction::JumpQuote,
    ]);
    assert_eq!(
        requests,
        vec![
            AiComposerRequest::Send(send),
            AiComposerRequest::Stop,
            AiComposerRequest::PickAttachments,
            AiComposerRequest::ExitAiMode,
            AiComposerRequest::OpenConversations,
            AiComposerRequest::JumpQuote,
        ]
    );
    assert!(composer_requests(Vec::new()).is_empty());
}

#[test]
fn restore_payload_brings_back_send_and_attachments() {
    let mut state = AiInputState::new();
    state.sync(&config());
    let payload = PromptSend {
        text: "hello".to_owned(),
        attachments: vec!["C:/a.png".to_owned(), "C:/b.png".to_owned()],
        provider: "OpenAI".to_owned(),
        model: "GPT-4.1".to_owned(),
        model_key: "m:0/0".to_owned(),
        effort_level: "medium".to_owned(),
        effort_value: "medium".to_owned(),
        command: None,
    };
    state.restore_payload(payload);
    assert_eq!(state.text(), "hello");
    assert_eq!(
        state.attachments(),
        &["C:/a.png".to_owned(), "C:/b.png".to_owned()]
    );
    // 已有新草稿时不覆盖用户输入，只补附件。
    let mut state = AiInputState::new();
    state.sync(&config());
    state.set_text("new draft");
    state.restore_payload(PromptSend {
        text: "old".to_owned(),
        attachments: vec!["C:/a.png".to_owned()],
        provider: String::new(),
        model: String::new(),
        model_key: String::new(),
        effort_level: String::new(),
        effort_value: String::new(),
        command: None,
    });
    assert_eq!(state.text(), "new draft");
    assert_eq!(state.attachments().len(), 1);
}

#[test]
fn height_hint_falls_back_before_first_frame_and_tracks_measurement() {
    let mut state = AiInputState::new();
    assert_eq!(state.last_height(), 0.0);
    assert_eq!(state.height_hint(), DEFAULT_COMPOSER_HEIGHT);
    // 模拟 show() 记录到的实际高度：提示值 = 卡片实际 + 外层留白。
    state.last_height = 118.0;
    assert_eq!(state.last_height(), 118.0);
    assert_eq!(state.height_hint(), 118.0 + COMPOSER_OUTER_V);
}
