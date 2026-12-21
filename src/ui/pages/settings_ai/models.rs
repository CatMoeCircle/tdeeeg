//! 模型与思考层级面板：上下文 / 输出上限 / 模态 / 思考等级。

use super::types::{field_rect, field_rect_resp, RED};
use crate::ai::protocol::RemoteModel;
use crate::settings::ai::{AiModelEntry, AiProviderEntry, AiThinkingLevel};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit as kit;
use crate::ui::components::widgets;
use crate::ui::pages::settings_page::SettingsCommand;
use eframe::egui::{
    self, Align, Color32, FontId, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

// ── 模型列表 ─────────────────────────────────────────────────

const CONTEXT_OPTIONS: [(&str, u32); 4] = [
    ("own.common.not_set", 0),
    ("256K", 256_000),
    ("512K", 512_000),
    ("1M", 1_000_000),
];

const OUTPUT_OPTIONS: [(&str, u32); 4] = [
    ("own.common.not_set", 0),
    ("32K", 32_000),
    ("64K", 64_000),
    ("128K", 128_000),
];

const MODALITY_PRESETS: [(&str, u8); 5] = [
    ("text", 1),
    ("image", 2),
    ("audio", 4),
    ("video", 8),
    ("file", 16),
];

const THINKING_LEVELS: [&str; 8] = [
    "off", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];

const DEFAULT_THINKING_LEVELS: [(&str, &str); 4] = [
    ("off", ""),
    ("low", "low"),
    ("medium", "medium"),
    ("high", "high"),
];

fn default_thinking_levels() -> Vec<AiThinkingLevel> {
    DEFAULT_THINKING_LEVELS
        .iter()
        .map(|(l, v)| AiThinkingLevel {
            level: (*l).to_owned(),
            value: (*v).to_owned(),
        })
        .collect()
}

/// 把 token 数格式化成下拉里的紧凑写法：1000000 → 1.0M，393000 → 393K。
pub(super) fn format_token_count(tokens: u32) -> String {
    if tokens >= 1_000_000_000 {
        format!("{:.1}B", tokens as f64 / 1_000_000_000.0)
    } else if tokens >= 1_000_000 {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.0}K", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

/// 上限下拉：标准档位之外，如果已从供应商自动带入非标准值（例如 393K），
/// 把它也作为一个选项加进去并按数值排序，避免显示成「—」。
fn token_select(
    ui: &mut Ui,
    id: &str,
    width: f32,
    value: &mut u32,
    presets: &[(&str, u32)],
    changed: &mut bool,
) {
    let mut options: Vec<(String, u32)> = presets
        .iter()
        .map(|(label, tokens)| ((*label).to_string(), *tokens))
        .collect();
    let mut current = options.iter().position(|(_, tokens)| *tokens == *value);
    if *value != 0 && current.is_none() {
        options.push((format_token_count(*value), *value));
        options.sort_by_key(|(_, tokens)| *tokens);
        current = options.iter().position(|(_, tokens)| *tokens == *value);
    }
    let labels: Vec<(&str, bool)> = options
        .iter()
        .map(|(label, _)| (label.as_str(), true))
        .collect();
    if let Some(index) = kit::select_outline(ui, id, width, &labels, current) {
        if options[index].1 != *value {
            *value = options[index].1;
            *changed = true;
        }
    }
}

/// 模型搜索：按 ID 或展示名做不区分大小写的子串匹配。
fn filter_remote_models<'a>(models: &'a [RemoteModel], query: &str) -> Vec<&'a RemoteModel> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return models.iter().collect();
    }
    models
        .iter()
        .filter(|model| {
            model.id.to_lowercase().contains(&needle)
                || (!model.name.is_empty() && model.name.to_lowercase().contains(&needle))
        })
        .collect()
}

fn add_remote_model(p: &mut AiProviderEntry, model: &RemoteModel) -> bool {
    let id = model.id.trim();
    if id.is_empty() || p.models.iter().any(|entry| entry.id == id) {
        return false;
    }
    p.models.push(AiModelEntry::from_remote(model));
    true
}

fn add_typed_model(p: &mut AiProviderEntry, query: &str) -> bool {
    let id = query.trim();
    if id.is_empty() || p.models.iter().any(|entry| entry.id == id) {
        return false;
    }
    p.models.push(AiModelEntry::new(id));
    true
}

fn remote_model_meta(model: &RemoteModel) -> String {
    let mut parts = Vec::new();
    if model.context_length > 0 {
        let value = format_token_count(model.context_length);
        parts.push(crate::i18n::tr_named(
            "own.common.context_n",
            &[("n", value.as_str())],
        ));
    }
    if model.max_output > 0 {
        let value = format_token_count(model.max_output);
        parts.push(crate::i18n::tr_named(
            "own.common.output_n",
            &[("n", value.as_str())],
        ));
    }
    parts.join(" · ")
}

fn remote_model_row_height(model: &RemoteModel) -> f32 {
    let id = model.id.trim();
    let name = model.name.trim();
    let show_id = !name.is_empty() && name != id;
    let mut height = 8.0_f32 + 19.0;
    if show_id {
        height += 15.0;
    }
    if model.context_length > 0 || model.max_output > 0 {
        height += 15.0;
    }
    (height + 8.0).max(36.0)
}

/// 可添加模型下拉里的一行：展示名（没有则 ID）、可选的 ID 副标题、元数据，
/// 右侧 + 表示可添加、蓝勾表示已加入模型列表。返回是否点击了未添加项。
fn remote_model_row(ui: &mut Ui, width: f32, model: &RemoteModel, added: bool) -> bool {
    let id = model.id.trim();
    let name = model.name.trim();
    let show_id = !name.is_empty() && name != id;
    let title = if name.is_empty() { id } else { name };
    let meta = remote_model_meta(model);
    let height = remote_model_row_height(model);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    if resp.hovered() && !added {
        ui.painter()
            .with_clip_rect(rect)
            .rect_filled(rect, 8.0, theme::list_hover());
    }
    let text_left = rect.left() + 8.0;
    let text_max = (width - 44.0).max(40.0);
    let mut y = rect.top() + 8.0;
    widgets::paint_truncated(
        ui,
        Pos2::new(text_left, y),
        title,
        14.0,
        theme::text_primary(),
        text_max,
    );
    y += 19.0;
    if show_id {
        widgets::paint_truncated(
            ui,
            Pos2::new(text_left, y),
            id,
            11.5,
            theme::text_muted(),
            text_max,
        );
        y += 15.0;
    }
    if !meta.is_empty() {
        widgets::paint_truncated(
            ui,
            Pos2::new(text_left, y),
            &meta,
            11.5,
            theme::text_faint(),
            text_max,
        );
    }
    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 16.0, rect.center().y),
        Vec2::splat(15.0),
    );
    if added {
        icons::paint(ui, Icon::Check, icon_rect, theme::brand());
    } else {
        icons::paint(ui, Icon::Plus, icon_rect, theme::text_muted());
    }
    resp.clicked() && !added
}

/// 搜索内容没有匹配任何已获取模型时的「直接添加」行（回车 / 点击均可）。
fn custom_model_row(ui: &mut Ui, width: f32, query: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::click());
    if resp.hovered() {
        ui.painter()
            .with_clip_rect(rect)
            .rect_filled(rect, 8.0, theme::list_hover());
    }
    icons::paint(
        ui,
        Icon::Plus,
        Rect::from_center_size(
            Pos2::new(rect.left() + 16.0, rect.center().y),
            Vec2::splat(14.0),
        ),
        theme::text_muted(),
    );
    let text = crate::i18n::tr_fmt("own.ai_settings.add_model", &[query.trim().to_string()]);
    widgets::paint_truncated(
        ui,
        Pos2::new(rect.left() + 30.0, rect.center().y - 8.0),
        &text,
        13.0,
        theme::text_primary(),
        (width - 46.0).max(40.0),
    );
    resp.clicked()
}

/// 模态复选框（15px 圆角方块 + 12px 文案）。
fn checkbox_label(ui: &mut Ui, checked: bool, label: &str, disabled: bool) -> bool {
    let g = ui.painter().layout_no_wrap(
        label.to_owned(),
        FontId::proportional(12.0),
        theme::text_muted(),
    );
    let w = 15.0 + 6.0 + g.size().x;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 20.0), Sense::click());
    let box_r = Rect::from_center_size(
        Pos2::new(rect.left() + 7.5, rect.center().y),
        Vec2::splat(15.0),
    );
    ui.painter().rect_filled(
        box_r,
        4.0,
        if checked {
            theme::brand()
        } else {
            theme::segmented_track()
        },
    );
    ui.painter().rect_stroke(
        box_r,
        4.0,
        Stroke::new(
            1.0,
            if checked {
                theme::brand()
            } else {
                theme::divider()
            },
        ),
        StrokeKind::Inside,
    );
    if checked {
        icons::paint(ui, Icon::Check, box_r.shrink(3.0), theme::on_brand());
    }
    widgets::text(
        ui,
        Pos2::new(box_r.right() + 6.0, rect.center().y - 7.0),
        label,
        12.0,
        if disabled {
            theme::text_faint()
        } else {
            theme::text_muted()
        },
    );
    resp.clicked() && !disabled
}

/// 「标题 + 搜索 + 箭头」能同行的最小宽度。窄于它（安卓手机约 260pt 宽）时搜索框
/// 另起一行，标题不再被 200pt 的搜索框压住。
const MODELS_HEADER_INLINE_MIN_W: f32 = 360.0;

/// 展开模型列表时是否该自动拉一次供应商模型（等价于点「连接测试」）。
/// 只在用户动作（展开 / 点输入框 / 切供应商）时调用一次，不是每帧都发。
pub(super) fn can_auto_fetch_models(p: &AiProviderEntry) -> bool {
    !p.pending
        && !p.name.trim().is_empty()
        && !p.endpoint.trim().is_empty()
        && p.available_models.is_empty()
        && matches!(p.test_state, 0 | 2)
}

/// 模型卡片：与「自定义」相同的可折叠圆角描边卡片。
///
/// 折叠时只保留 46pt 标题行；点击标题栏或右侧箭头展开后，宽屏时搜索框留在标题行内，
/// 窄屏时标题与搜索框分两行，全部模型行由同一个外框包住。
pub(super) fn models_panel(
    ui: &mut Ui,
    p: &mut AiProviderEntry,
    query: &mut String,
    open: &mut bool,
    provider_idx: usize,
    commands: &mut Vec<SettingsCommand>,
) -> bool {
    let mut changed = false;
    egui::Frame::new()
        .stroke(Stroke::new(1.0, theme::divider()))
        .corner_radius(12)
        .show(ui, |ui| {
            let width = ui.available_width();
            ui.set_width(width);
            let (row, _) = ui.allocate_exact_size(Vec2::new(width, 46.0), Sense::hover());
            widgets::text_left_vcenter(
                ui,
                row.left() + 16.0,
                row.center().y,
                "own.ai_settings.model_list",
                14.0,
                theme::text_primary(),
            );
            icons::paint(
                ui,
                if *open {
                    Icon::ChevronLeft
                } else {
                    Icon::ChevronRight
                },
                Rect::from_center_size(
                    Pos2::new(row.right() - 20.0, row.center().y),
                    Vec2::splat(15.0),
                ),
                theme::text_muted(),
            );
            if !*open {
                let resp = ui.interact(
                    row,
                    ui.scope_id().with(("ai_models_toggle", provider_idx)),
                    Sense::click(),
                );
                if resp.clicked() {
                    *open = true;
                    // 展开即自动拉取供应商返回的模型列表，不需要先点「连接测试」。
                    if can_auto_fetch_models(p) {
                        commands.push(SettingsCommand::AiTestProvider(p.name.clone()));
                    }
                }
                return;
            }
            let (field_w, search_rect) = if width >= MODELS_HEADER_INLINE_MIN_W {
                // 宽屏：搜索框放在标题行右侧，标题区域与箭头区域分别响应折叠。
                let field_w = 200.0;
                let gap = 8.0;
                let search_rect = Rect::from_min_size(
                    Pos2::new(row.right() - 44.0 - field_w, row.center().y - 14.0),
                    Vec2::new(field_w, 28.0),
                );
                // 标题区域与箭头区域分别响应点击，把搜索框完全让给输入控件，
                // 点击搜索框不会误折叠卡片。
                let title_zone = Rect::from_min_max(
                    row.left_top(),
                    Pos2::new(search_rect.left() - gap, row.bottom()),
                );
                let title_resp = ui.interact(
                    title_zone,
                    ui.scope_id().with(("ai_models_toggle_title", provider_idx)),
                    Sense::click(),
                );
                let arrow_zone = Rect::from_min_max(
                    Pos2::new(search_rect.right() + gap, row.top()),
                    row.right_bottom(),
                );
                let arrow_resp = ui.interact(
                    arrow_zone,
                    ui.scope_id().with(("ai_models_toggle_arrow", provider_idx)),
                    Sense::click(),
                );
                if title_resp.clicked() || arrow_resp.clicked() {
                    *open = false;
                    return;
                }
                (field_w, search_rect)
            } else {
                // 窄屏：标题行整行是折叠热区，搜索框另起一行（左右各 16 内边距），
                // 标题文字不再和搜索框叠在一起。
                let collapse = ui.interact(
                    row,
                    ui.scope_id()
                        .with(("ai_models_toggle_narrow", provider_idx)),
                    Sense::click(),
                );
                if collapse.clicked() {
                    *open = false;
                    return;
                }
                let (srow, _) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::hover());
                let field_w = (width - 32.0).max(120.0);
                let search_rect = Rect::from_min_size(
                    Pos2::new(srow.left() + 16.0, srow.center().y - 14.0),
                    Vec2::new(field_w, 28.0),
                );
                (field_w, search_rect)
            };
            let resp = field_rect_resp(
                ui,
                search_rect,
                "own.common.search_models",
                query,
                false,
                12.0,
            );
            // 搜索框还没有可选模型时（例如面板是切供应商后保持展开的），点输入框也补拉一次。
            if resp.clicked() && can_auto_fetch_models(p) {
                commands.push(SettingsCommand::AiTestProvider(p.name.clone()));
            }
            changed |= egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: 16,
                    right: 16,
                    top: 0,
                    bottom: 16,
                })
                .show(ui, |ui| {
                    let width = ui.available_width();
                    ui.set_width(width);
                    models_panel_contents(ui, p, query, &resp, field_w, provider_idx)
                })
                .inner;
        });
    changed
}

/// 已展开的模型卡片正文：每个模型 = id/名称/展开/删除，展开后是上下文/输出/模态/推理等级。
fn models_panel_contents(
    ui: &mut Ui,
    p: &mut AiProviderEntry,
    query: &mut String,
    resp: &egui::Response,
    field_w: f32,
    provider_idx: usize,
) -> bool {
    let mut changed = false;
    let enter =
        ui.input(|i| i.key_pressed(egui::Key::Enter)) && (resp.has_focus() || resp.lost_focus());
    let open_trigger = resp.clicked() || (resp.has_focus() && resp.changed());
    let mut add_remote: Option<RemoteModel> = None;
    let mut add_custom = false;
    {
        let trimmed = query.trim().to_string();
        let matches = filter_remote_models(&p.available_models, &trimmed);
        let show_custom = !trimmed.is_empty() && matches.is_empty();
        if !p.available_models.is_empty() || show_custom {
            let popup_id = ui.scope_id().with(("ai_model_picker", provider_idx));
            egui::Popup::from_response(resp)
                .id(popup_id)
                .open_memory(open_trigger.then_some(egui::SetOpenCommand::Bool(true)))
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .gap(4.0)
                .width(field_w)
                .frame(
                    egui::Frame::new()
                        .fill(theme::card_bg())
                        .stroke(Stroke::new(1.0, theme::divider()))
                        .corner_radius(12)
                        .shadow(theme::glass_shadow())
                        .inner_margin(egui::Margin::same(4)),
                )
                .show(|ui| {
                    let row_w = (field_w - 8.0).max(120.0);
                    ui.set_width(row_w);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if show_custom {
                        if custom_model_row(ui, row_w, &trimmed) {
                            add_custom = true;
                        }
                    } else {
                        let content_h: f32 = matches
                            .iter()
                            .map(|model| remote_model_row_height(model))
                            .sum();
                        let visible_h = content_h.min(260.0);
                        egui::ScrollArea::vertical()
                            .id_salt(("ai_model_scroll", provider_idx))
                            .max_height(visible_h)
                            .min_scrolled_height(visible_h)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                for model in &matches {
                                    let added = p.models.iter().any(|entry| entry.id == model.id);
                                    if remote_model_row(ui, row_w, model, added) && !added {
                                        // 只复制选中的一个模型：选中后要写入 models，
                                        // 不能继续借用 available_models（H11）。
                                        add_remote = Some((**model).clone());
                                    }
                                }
                            });
                    }
                });
        }
    }
    if enter {
        let wanted = query.trim().to_string();
        if !wanted.is_empty() {
            let matches = filter_remote_models(&p.available_models, &wanted);
            let chosen = matches
                .iter()
                .find(|model| {
                    model.id.eq_ignore_ascii_case(&wanted)
                        || model.name.eq_ignore_ascii_case(&wanted)
                })
                .or_else(|| matches.first())
                .map(|model| (**model).clone());
            if let Some(model) = chosen {
                add_remote = Some(model);
            } else {
                add_custom = true;
            }
        }
        query.clear();
    }
    if let Some(model) = add_remote {
        changed |= add_remote_model(p, &model);
    }
    if add_custom {
        let id = query.trim().to_string();
        changed |= add_typed_model(p, &id);
        query.clear();
    }

    let mut remove: Option<usize> = None;
    for mi in 0..p.models.len() {
        let mut toggle = false;
        let mut remove_now = false;
        egui::Frame::new()
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.0, theme::divider()))
            .corner_radius(8)
            .inner_margin(egui::Margin::same(6))
            .show(ui, |ui| {
                let width = ui.available_width();
                ui.set_width(width);
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                let ctrl = 28.0;
                // 手机窄屏（卡片正文约 216pt 宽）放不下 id + 名称 + 两个按钮四列：
                // id 与两个按钮占一行，名称独占下一行，输入框不再挤到只剩个把字符。
                let narrow_fields = width < 330.0;
                let rest = (width - ctrl * 2.0 - 18.0).max(120.0);
                let w_id = rest * 0.55;
                let w_name = rest - w_id;
                ui.horizontal(|ui| {
                    let id_w = if narrow_fields {
                        (ui.available_width() - ctrl * 2.0 - 12.0).max(120.0)
                    } else {
                        w_id
                    };
                    let (r, _) = ui.allocate_exact_size(Vec2::new(id_w, 32.0), Sense::hover());
                    let before = p.models[mi].id.clone();
                    field_rect(
                        ui,
                        r,
                        "own.ai_settings.e_g_gpt_4o",
                        &mut p.models[mi].id,
                        false,
                        13.0,
                    );
                    if p.models[mi].id != before {
                        changed = true;
                        if p.models[mi].id.trim().is_empty() {
                            p.models[mi].id = before;
                        }
                    }
                    if !narrow_fields {
                        let (r, _) =
                            ui.allocate_exact_size(Vec2::new(w_name, 32.0), Sense::hover());
                        let before = p.models[mi].name.clone();
                        field_rect(
                            ui,
                            r,
                            "own.common.e_g_gpt_4o",
                            &mut p.models[mi].name,
                            false,
                            13.0,
                        );
                        if p.models[mi].name != before {
                            changed = true;
                        }
                    }
                    let (r, eresp) = ui.allocate_exact_size(Vec2::splat(ctrl), Sense::click());
                    if eresp.clicked() {
                        toggle = true;
                    }
                    icons::paint(
                        ui,
                        if p.models[mi].open {
                            Icon::ChevronLeft
                        } else {
                            Icon::ChevronRight
                        },
                        Rect::from_center_size(r.center(), Vec2::splat(16.0)),
                        theme::text_muted(),
                    );
                    let (r, dresp) = ui.allocate_exact_size(Vec2::splat(ctrl), Sense::click());
                    if dresp.clicked() {
                        remove_now = true;
                    }
                    icons::paint(
                        ui,
                        Icon::Trash2,
                        Rect::from_center_size(r.center(), Vec2::splat(15.0)),
                        if dresp.hovered() {
                            RED
                        } else {
                            theme::text_faint()
                        },
                    );
                });
                if narrow_fields {
                    ui.add_space(4.0);
                    let (r, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::hover());
                    let before = p.models[mi].name.clone();
                    field_rect(
                        ui,
                        r,
                        "own.common.e_g_gpt_4o",
                        &mut p.models[mi].name,
                        false,
                        13.0,
                    );
                    if p.models[mi].name != before {
                        changed = true;
                    }
                }
                if !p.models[mi].open {
                    return;
                }
                ui.add_space(2.0);
                let m = &mut p.models[mi];
                ui.columns(2, |cols| {
                    {
                        let ui = &mut cols[0];
                        let (lr, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 16.0),
                            Sense::hover(),
                        );
                        widgets::text(
                            ui,
                            Pos2::new(lr.left(), lr.top()),
                            "own.common.context_length",
                            12.0,
                            theme::text_muted(),
                        );
                        token_select(
                            ui,
                            &format!("ai_ctx_{provider_idx}_{mi}"),
                            ui.available_width(),
                            &mut m.context_length,
                            &CONTEXT_OPTIONS,
                            &mut changed,
                        );
                    }
                    {
                        let ui = &mut cols[1];
                        let (lr, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 16.0),
                            Sense::hover(),
                        );
                        widgets::text(
                            ui,
                            Pos2::new(lr.left(), lr.top()),
                            "own.common.max_output",
                            12.0,
                            theme::text_muted(),
                        );
                        token_select(
                            ui,
                            &format!("ai_out_{provider_idx}_{mi}"),
                            ui.available_width(),
                            &mut m.max_output,
                            &OUTPUT_OPTIONS,
                            &mut changed,
                        );
                    }
                });
                ui.add_space(2.0);
                let (lr, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
                widgets::text(
                    ui,
                    Pos2::new(lr.left(), lr.top()),
                    "own.common.modality",
                    12.0,
                    theme::text_muted(),
                );
                // 模态标签一行放不下时自动折行（窄屏 5 个复选框不互相挤压 / 溢出卡片）。
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;
                    let current = if m.modality == 0 { 1u8 } else { m.modality };
                    for (label, bit) in MODALITY_PRESETS {
                        let checked = current & bit != 0;
                        let disabled = checked && current.count_ones() == 1;
                        if checkbox_label(ui, checked, label, disabled) {
                            m.modality = if checked {
                                current & !bit
                            } else {
                                current | bit
                            };
                            changed = true;
                        }
                    }
                });
                ui.add_space(2.0);
                egui::Frame::new()
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::new(1.0, theme::divider()))
                    .corner_radius(8)
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        let width = ui.available_width();
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                        ui.horizontal(|ui| {
                            let (lr, _) =
                                ui.allocate_exact_size(Vec2::new(64.0, 20.0), Sense::hover());
                            widgets::text(
                                ui,
                                Pos2::new(lr.left(), lr.top() + 1.0),
                                "own.common.reasoning_levels",
                                12.0,
                                theme::text_muted(),
                            );
                            let (ir, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                            icons::paint(
                                ui,
                                Icon::Info,
                                Rect::from_center_size(ir.center(), Vec2::splat(13.0)),
                                theme::text_faint(),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let before = m.think_on;
                                widgets::switch(ui, &mut m.think_on);
                                if m.think_on != before {
                                    changed = true;
                                    if m.think_on && m.thinking.is_empty() {
                                        m.thinking = default_thinking_levels();
                                    }
                                }
                            });
                        });
                        if m.think_on {
                            let total = ui.available_width();
                            let c3 = 24.0;
                            let gap = 6.0;
                            let usable = (total - c3 - gap * 3.0).max(132.0);
                            // 档位名（medium / minimal 等）必须能单行放进 select：字号 13 的文本宽 + 左右
                            // 内边距与箭头。窄屏按 0.36 分只剩 ~68pt，medium 会被折成 med / ium 两行。
                            let mut level_text_w = 0.0_f32;
                            for label in THINKING_LEVELS {
                                level_text_w = level_text_w.max(
                                    ui.painter()
                                        .layout_no_wrap(
                                            label.to_string(),
                                            FontId::proportional(13.0),
                                            theme::text_primary(),
                                        )
                                        .size()
                                        .x,
                                );
                            }
                            for level in &m.thinking {
                                level_text_w = level_text_w.max(
                                    ui.painter()
                                        .layout_no_wrap(
                                            level.level.clone(),
                                            FontId::proportional(13.0),
                                            theme::text_primary(),
                                        )
                                        .size()
                                        .x,
                                );
                            }
                            let c1 = (usable * 0.36)
                                .max(level_text_w + 48.0)
                                .min((usable - 60.0).max(56.0));
                            let c2 = (usable - c1).max(60.0);
                            ui.horizontal(|ui| {
                                let (r, _) =
                                    ui.allocate_exact_size(Vec2::new(c1, 16.0), Sense::hover());
                                widgets::text(
                                    ui,
                                    Pos2::new(r.left(), r.top()),
                                    "own.common.level",
                                    11.0,
                                    theme::text_faint(),
                                );
                                let (r, _) =
                                    ui.allocate_exact_size(Vec2::new(c2, 16.0), Sense::hover());
                                widgets::text(
                                    ui,
                                    Pos2::new(r.left(), r.top()),
                                    "own.common.api_value",
                                    11.0,
                                    theme::text_faint(),
                                );
                            });
                            let mut del: Option<usize> = None;
                            for li in 0..m.thinking.len() {
                                ui.horizontal(|ui| {
                                    let custom_level = m.thinking[li].level.clone();
                                    let mut level_opts: Vec<(&str, bool)> =
                                        THINKING_LEVELS.iter().map(|s| (*s, true)).collect();
                                    let mut level_cur =
                                        THINKING_LEVELS.iter().position(|s| *s == custom_level);
                                    if level_cur.is_none() {
                                        level_opts.insert(0, (custom_level.as_str(), true));
                                        level_cur = Some(0);
                                    }
                                    if let Some(i) = kit::select_outline(
                                        ui,
                                        &format!("ai_think_{provider_idx}_{mi}_{li}"),
                                        c1,
                                        &level_opts,
                                        level_cur,
                                    ) {
                                        m.thinking[li].level = level_opts[i].0.to_owned();
                                        changed = true;
                                    }
                                    let (r, _) =
                                        ui.allocate_exact_size(Vec2::new(c2, 28.0), Sense::hover());
                                    let before = m.thinking[li].value.clone();
                                    field_rect(
                                        ui,
                                        r,
                                        "own.common.empty_thinking_off",
                                        &mut m.thinking[li].value,
                                        false,
                                        12.5,
                                    );
                                    if m.thinking[li].value != before {
                                        changed = true;
                                    }
                                    let off = m.thinking[li].level == "off";
                                    let disabled = off || m.thinking.len() <= 1;
                                    let (r, dresp) = ui.allocate_exact_size(
                                        Vec2::splat(c3),
                                        if disabled {
                                            Sense::hover()
                                        } else {
                                            Sense::click()
                                        },
                                    );
                                    icons::paint(
                                        ui,
                                        Icon::Trash2,
                                        Rect::from_center_size(r.center(), Vec2::splat(14.0)),
                                        if disabled {
                                            theme::text_faint()
                                        } else if dresp.hovered() {
                                            RED
                                        } else {
                                            theme::text_faint()
                                        },
                                    );
                                    if !disabled && dresp.clicked() {
                                        del = Some(li);
                                    }
                                });
                            }
                            if let Some(li) = del {
                                if m.thinking.len() > 1 && m.thinking[li].level != "off" {
                                    m.thinking.remove(li);
                                    changed = true;
                                }
                            }
                            if kit::small_button(ui, "own.common.add_level", false) {
                                let used: Vec<String> =
                                    m.thinking.iter().map(|l| l.level.clone()).collect();
                                let mut next = format!("level{}", m.thinking.len() + 1);
                                for cand in THINKING_LEVELS {
                                    if !used.iter().any(|u| u == cand) {
                                        next = cand.to_owned();
                                        break;
                                    }
                                }
                                let value = if next == "off" {
                                    String::new()
                                } else {
                                    next.clone()
                                };
                                m.thinking.push(AiThinkingLevel { level: next, value });
                                changed = true;
                            }
                        } else {
                            let (lr, _) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 18.0),
                                Sense::hover(),
                            );
                            widgets::text(
                                ui,
                                Pos2::new(lr.left(), lr.top() + 2.0),
                                "own.common.off_this_model_shows_no_reasoning_levels",
                                11.0,
                                theme::text_faint(),
                            );
                        }
                    });
            });
        if toggle {
            p.models[mi].open = !p.models[mi].open;
        }
        if remove_now {
            remove = Some(mi);
        }
    }
    if let Some(mi) = remove {
        p.models.remove(mi);
        changed = true;
    }
    changed
}
