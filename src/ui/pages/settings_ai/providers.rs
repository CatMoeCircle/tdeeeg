//! 供应商列表、自定义供应商表单、模型面板入口与供应商编辑器。

use super::models::{can_auto_fetch_models, models_panel};
use super::page::ai_caption;
use super::types::{label_field, right_text, truncate, AMBER, RED};
use crate::settings::ai::{AiExtra, AiProviderEntry};
use crate::theme;
use crate::ui::components::ai_icons;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit as kit;
use crate::ui::components::widgets;
use crate::ui::pages::settings_page::SettingsCommand;
use eframe::egui::{
    self, Align, Color32, FontId, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

const FORMAT_LABELS: [&str; 3] = ["OpenAI Completions", "OpenAI Responses", "Anthropic"];

// ── 供应商胶囊 ────────────────────────────────────────────────

/// 虚线圆角描边（「+ 添加供应商」胶囊）。
fn dashed_round_rect(ui: &Ui, rect: Rect, radius: f32, color: Color32) {
    let r = radius
        .min(rect.width() * 0.5)
        .min(rect.height() * 0.5)
        .max(0.0);
    let mut pts: Vec<Pos2> = Vec::new();
    let seg = 6;
    let half_pi = std::f32::consts::FRAC_PI_2;
    pts.push(Pos2::new(rect.left() + r, rect.top()));
    pts.push(Pos2::new(rect.right() - r, rect.top()));
    let tr = Pos2::new(rect.right() - r, rect.top() + r);
    for k in 1..=seg {
        let a = -half_pi + half_pi * k as f32 / seg as f32;
        pts.push(Pos2::new(tr.x + r * a.cos(), tr.y + r * a.sin()));
    }
    pts.push(Pos2::new(rect.right(), rect.bottom() - r));
    let br = Pos2::new(rect.right() - r, rect.bottom() - r);
    for k in 1..=seg {
        let a = half_pi * k as f32 / seg as f32;
        pts.push(Pos2::new(br.x + r * a.cos(), br.y + r * a.sin()));
    }
    pts.push(Pos2::new(rect.left() + r, rect.bottom()));
    let bl = Pos2::new(rect.left() + r, rect.bottom() - r);
    for k in 1..=seg {
        let a = half_pi + half_pi * k as f32 / seg as f32;
        pts.push(Pos2::new(bl.x + r * a.cos(), bl.y + r * a.sin()));
    }
    pts.push(Pos2::new(rect.left(), rect.top() + r));
    let tl = Pos2::new(rect.left() + r, rect.top() + r);
    for k in 1..=seg {
        let a = std::f32::consts::PI + half_pi * k as f32 / seg as f32;
        pts.push(Pos2::new(tl.x + r * a.cos(), tl.y + r * a.sin()));
    }
    let shapes = egui::Shape::dashed_line(&pts, Stroke::new(1.0, color), 4.0, 3.0);
    ui.painter().extend(shapes);
}

/// 供应商胶囊行（flex-wrap，gap 8）：24 头像/首字母 + 名称 + 无 Key 琥珀点；末尾虚线「+ 添加供应商」。
pub(super) fn provider_pills(
    ui: &mut Ui,
    extra: &mut AiExtra,
    changed: &mut bool,
    commands: &mut Vec<SettingsCommand>,
) {
    let models_open = extra.provider_models_open;
    let AiExtra {
        providers,
        selected_provider,
        ..
    } = extra;
    if *selected_provider >= providers.len() {
        *selected_provider = 0;
    }
    let mut widths: Vec<(Option<usize>, f32)> = Vec::new();
    for (i, p) in providers.iter().enumerate() {
        let name = if p.name.trim().is_empty() {
            crate::i18n::tr_owned("own.common.new_provider")
        } else {
            truncate(p.name.trim(), 12)
        };
        let g = ui
            .painter()
            .layout_no_wrap(name, FontId::proportional(13.5), theme::text_muted());
        let dot = if p.has_key() { 0.0 } else { 8.0 + 6.0 };
        widths.push((Some(i), 6.0 + 24.0 + 8.0 + g.size().x + dot + 12.0));
    }
    let add_label = "own.common.add_provider";
    let ag = ui.painter().layout_no_wrap(
        add_label.to_owned(),
        FontId::proportional(13.5),
        theme::text_faint(),
    );
    let add_w = 12.0 + 16.0 + 6.0 + ag.size().x + 12.0;
    widths.push((None, add_w));

    let gap = 8.0;
    let row_h = 36.0;
    let avail = ui.available_width();
    let origin = ui.cursor().min;
    let mut positions: Vec<(Option<usize>, Rect)> = Vec::new();
    let mut x = 0.0_f32;
    let mut y = 0.0_f32;
    for (idx, w) in &widths {
        if x > 0.0 && x + *w > avail {
            x = 0.0;
            y += row_h + gap;
        }
        positions.push((
            *idx,
            Rect::from_min_size(Pos2::new(origin.x + x, origin.y + y), Vec2::new(*w, row_h)),
        ));
        x += *w + gap;
    }
    let total_h = y + row_h;
    ui.allocate_exact_size(Vec2::new(avail, total_h), Sense::hover());

    let mut select: Option<usize> = None;
    let mut add = false;
    for (idx, rect) in positions {
        match idx {
            Some(i) => {
                if i >= providers.len() {
                    continue;
                }
                let selected = i == *selected_provider;
                let (name, has_key, icon) = {
                    let p = &providers[i];
                    (
                        if p.name.trim().is_empty() {
                            crate::i18n::tr_owned("own.common.new_provider")
                        } else {
                            truncate(p.name.trim(), 12)
                        },
                        p.has_key(),
                        p.icon.clone(),
                    )
                };
                let resp = ui.interact(rect, ui.scope_id().with(("ai_pill", i)), Sense::click());
                if resp.hovered() && !selected {
                    ui.painter().rect_filled(rect, 8.0, theme::list_hover());
                }
                ui.painter().rect_filled(
                    rect,
                    8.0,
                    if selected {
                        theme::brand_soft()
                    } else {
                        Color32::TRANSPARENT
                    },
                );
                ui.painter().rect_stroke(
                    rect,
                    8.0,
                    Stroke::new(
                        1.0,
                        if selected {
                            theme::brand()
                        } else {
                            theme::divider()
                        },
                    ),
                    StrokeKind::Inside,
                );
                let avatar = Rect::from_center_size(
                    Pos2::new(rect.left() + 6.0 + 12.0, rect.center().y),
                    Vec2::splat(24.0),
                );
                if icon.is_empty() {
                    let accent = providers[i]
                        .name
                        .chars()
                        .next()
                        .map(|c| c as u32 % 5)
                        .unwrap_or(0) as u8;
                    widgets::avatar(ui, avatar, &name, accent, 100, false);
                } else {
                    // 品牌图标（assets/ai/*.svg，纯 Rust 光栅化）
                    ai_icons::paint(ui, &icon, avatar);
                }
                let x = avatar.right() + 8.0;
                let color = if selected {
                    theme::text_primary()
                } else {
                    theme::text_muted()
                };
                let tw = widgets::text_left_vcenter(ui, x, rect.center().y, &name, 13.5, color);
                if !has_key {
                    ui.painter().circle_filled(
                        Pos2::new(x + tw + 8.0 + 3.0, rect.center().y),
                        3.0,
                        AMBER,
                    );
                }
                if resp.clicked() {
                    select = Some(i);
                }
            }
            None => {
                let resp = ui.interact(rect, ui.scope_id().with("ai_pill_add"), Sense::click());
                if resp.hovered() {
                    ui.painter().rect_filled(rect, 8.0, theme::list_hover());
                }
                dashed_round_rect(
                    ui,
                    rect,
                    8.0,
                    if resp.hovered() {
                        theme::brand()
                    } else {
                        theme::divider()
                    },
                );
                icons::paint(
                    ui,
                    Icon::Plus,
                    Rect::from_center_size(
                        Pos2::new(rect.left() + 12.0 + 8.0, rect.center().y),
                        Vec2::splat(16.0),
                    ),
                    theme::text_faint(),
                );
                widgets::text_left_vcenter(
                    ui,
                    rect.left() + 12.0 + 16.0 + 6.0,
                    rect.center().y,
                    add_label,
                    13.5,
                    theme::text_faint(),
                );
                if resp.clicked() {
                    add = true;
                }
            }
        }
    }
    if let Some(i) = select {
        *selected_provider = i;
        // 「模型列表」保持展开时切供应商：新供应商还没有模型列表，顺手自动拉一次。
        if models_open {
            if let Some(p) = providers.get(i) {
                if can_auto_fetch_models(p) {
                    commands.push(SettingsCommand::AiTestProvider(p.name.clone()));
                }
            }
        }
    }
    if add {
        if providers.last().map(|p| p.pending).unwrap_or(false) {
            *selected_provider = providers.len() - 1;
        } else {
            providers.push(AiProviderEntry::new_pending());
            *selected_provider = providers.len() - 1;
            *changed = true;
        }
    }
}

/// 「自定义请求头」多行编辑器：标题 + 4 行输入框 + 一行校验提示。
///
/// 格式与 `ai::protocol::parse_custom_headers` 一致（每行一条 `Key: Value`，
/// `#` 开头是注释）。非法行当场提示，不等到发请求（V3）。
fn headers_field(ui: &mut Ui, value: &mut String) -> bool {
    let (lr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
    widgets::text(
        ui,
        Pos2::new(lr.left(), lr.top()),
        "own.ai_settings.custom_request_headers",
        12.0,
        theme::text_muted(),
    );
    let (fr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 88.0), Sense::hover());
    ui.painter().rect_filled(fr, 8.0, theme::segmented_track());
    ui.painter().rect_stroke(
        fr,
        8.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let inner = fr.shrink2(Vec2::new(9.0, 8.0));
    let hint = crate::i18n::tr_owned(
        "own.ai_settings.one_per_line_key_value_leave_blank_for_default_request_headers",
    );
    let response = ui
        .scope_builder(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(Layout::top_down(Align::Min)),
            |ui| {
                ui.add(
                    egui::TextEdit::multiline(value)
                        .frame(egui::Frame::NONE)
                        .margin(egui::Margin::same(0))
                        .hint_text(hint)
                        .font(FontId::proportional(13.0))
                        .desired_width(inner.width())
                        .desired_rows(4),
                )
            },
        )
        .inner;
    // scope_builder 会把父 Ui 的光标推进到子 Ui 的最小矩形底（比外框 fr 底更靠上），
    // 不校正的话下面的校验提示会压在输入框下边框上。显式把光标收回到外框底部。
    ui.advance_cursor_after_rect(fr);
    ui.add_space(6.0);
    let (text, color) = match crate::ai::protocol::parse_custom_headers(value) {
        Err(err) => (err, RED),
        Ok(headers) if headers.is_empty() => (
            crate::i18n::tr_owned(
                "own.ai_settings.the_default_request_headers_already_include_an_app_source_field",
            ),
            theme::text_faint(),
        ),
        Ok(headers) => (
            crate::i18n::tr_fmt(
                "own.ai_settings.custom_request_headers_set_headers_with_the_same_name_override_t",
                &[headers.len().to_string()],
            ),
            theme::text_faint(),
        ),
    };
    // 校验 / 提示文案可能很长（错误信息带列号），按卡片宽度自动换行，不溢出被裁掉。
    let width = ui.available_width();
    let galley = widgets::wrap_galley_raw(ui, &text, 11.5, color, width);
    let (nr, _) =
        ui.allocate_exact_size(Vec2::new(width, galley.size().y.max(16.0)), Sense::hover());
    widgets::paint_wrapped(ui, Pos2::new(nr.left(), nr.top()), &galley, color);
    response.changed()
}

/// 连接测试行：实际动作是获取供应商模型列表，状态回写 `test_state` / `available_models`。
fn connection_test_row(ui: &mut Ui, p: &AiProviderEntry, commands: &mut Vec<SettingsCommand>) {
    // 连接成功后「N 个模型」显示供应商 /models 返回的模型数（可添加列表）；
    // 未测试 / 失败时仍显示本地已添加的模型数。
    let model_count = if p.test_state == 1 {
        p.available_models.len()
    } else {
        p.models.len()
    }
    .to_string();
    let hint = match p.test_state {
        3 => crate::i18n::tr_owned("own.common.fetching"),
        1 => crate::i18n::tr_fmt("own.settings-misc.models_connected", &[model_count]),
        2 => crate::i18n::tr_fmt(
            "own.settings-misc.models_connection_failed_tap_to_retry",
            &[model_count],
        ),
        _ => crate::i18n::tr_fmt(
            "own.settings-misc.models_tap_to_test_connection",
            &[model_count],
        ),
    };
    let color = match p.test_state {
        1 => theme::success(),
        2 => theme::error(),
        3 => theme::text_muted(),
        _ => theme::text_faint(),
    };
    let width = ui.available_width();
    let label_w = ui
        .painter()
        .layout_no_wrap(
            crate::i18n::tr_owned("own.common.connection_test"),
            FontId::proportional(14.0),
            theme::text_primary(),
        )
        .size()
        .x;
    let hint_w = ui
        .painter()
        .layout_no_wrap(hint.clone(), FontId::proportional(12.0), color)
        .size()
        .x;
    // 标签和状态同一行放不下时（窄屏 / 英文长句）状态另起一行，避免左右两段撞字。
    let stacked = label_w + 12.0 + hint_w > width;
    let hint_galley = stacked.then(|| widgets::wrap_galley_raw(ui, &hint, 12.0, color, width));
    let height = hint_galley
        .as_ref()
        .map_or(46.0, |g| 28.0 + g.size().y + 8.0);
    let (row, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    widgets::text(
        ui,
        Pos2::new(
            row.left(),
            if stacked {
                row.top() + 6.0
            } else {
                row.center().y - 9.0
            },
        ),
        "own.common.connection_test",
        14.0,
        theme::text_primary(),
    );
    if let Some(galley) = &hint_galley {
        widgets::paint_wrapped(ui, Pos2::new(row.left(), row.top() + 28.0), galley, color);
    } else {
        right_text(ui, row.right(), row.center().y, &hint, 12.0, color);
    }
    if response.clicked() {
        commands.push(SettingsCommand::AiTestProvider(p.name.clone()));
    }
}

/// 一个图标选择格：`None` = 默认（首字母头像），`Some(i)` = `ai_icons::all()[i]`。
/// 宽屏一行摆开与窄屏网格共用同一份选中 / 点击 / 描边逻辑。
fn icon_choice_cell(
    ui: &mut Ui,
    p: &mut AiProviderEntry,
    choice: Option<usize>,
    rect: Rect,
    changed: &mut bool,
) {
    let sel = match choice {
        None => p.icon.is_empty(),
        Some(i) => ai_icons::all().get(i).is_some_and(|def| p.icon == def.key),
    };
    let resp = ui.interact(
        rect,
        ui.scope_id().with(("ai_provider_icon_cell", choice)),
        Sense::click(),
    );
    ui.painter().rect_filled(
        rect,
        16.0,
        if sel {
            theme::brand_softer()
        } else {
            theme::segmented_track()
        },
    );
    match choice {
        None => {
            widgets::avatar(
                ui,
                rect.shrink(4.0),
                if p.name.trim().is_empty() {
                    "?"
                } else {
                    p.name.trim()
                },
                1,
                100,
                false,
            );
        }
        Some(i) => {
            if let Some(def) = ai_icons::all().get(i) {
                ai_icons::paint(ui, def.key, rect.shrink(4.0));
            }
        }
    }
    if sel {
        ui.painter().rect_stroke(
            rect,
            16.0,
            Stroke::new(1.5, theme::brand()),
            StrokeKind::Inside,
        );
    }
    if resp.clicked() && !sel {
        match choice {
            None => p.icon.clear(),
            Some(i) => {
                if let Some(def) = ai_icons::all().get(i) {
                    p.icon = def.key.to_string();
                }
            }
        }
        *changed = true;
    }
}

/// 「自定义」可折叠卡片：外层圆角描边同时包住标题栏与展开内容
/// （图标选择、接口协议、自定义请求头）。
fn custom_section(
    ui: &mut Ui,
    p: &mut AiProviderEntry,
    open: &mut bool,
    note: &mut Option<String>,
) -> bool {
    let mut changed = false;
    egui::Frame::new()
        .stroke(Stroke::new(1.0, theme::divider()))
        .corner_radius(12)
        .show(ui, |ui| {
            let width = ui.available_width();
            ui.set_width(width);
            let (row, resp) = ui.allocate_exact_size(Vec2::new(width, 46.0), Sense::click());
            widgets::text_left_vcenter(
                ui,
                row.left() + 16.0,
                row.center().y,
                "AutoDownloadCustom",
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
            if resp.clicked() {
                *open = !*open;
            }
            if !*open {
                return;
            }
            egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: 16,
                    right: 16,
                    top: 8,
                    bottom: 16,
                })
                .show(ui, |ui| {
                    let width = ui.available_width();
                    ui.set_width(width);
                    let (icon_row, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::hover());
                    let preview = Rect::from_center_size(
                        Pos2::new(icon_row.left() + 18.0, icon_row.center().y),
                        Vec2::splat(36.0),
                    );
                    if p.icon.is_empty() {
                        let accent = p.name.chars().next().map(|c| c as u32 % 5).unwrap_or(0) as u8;
                        widgets::avatar(
                            ui,
                            preview,
                            if p.name.trim().is_empty() {
                                "?"
                            } else {
                                p.name.trim()
                            },
                            accent,
                            100,
                            false,
                        );
                    } else {
                        ai_icons::paint(ui, &p.icon, preview);
                    }
                    widgets::text(
                        ui,
                        Pos2::new(preview.right() + 10.0, icon_row.center().y - 7.0),
                        "own.common.icon",
                        12.0,
                        theme::text_muted(),
                    );
                    if icon_row.width() < 600.0 {
                        // 窄屏：11 个图标横排（约 502pt）会溢出卡片。改成按可用宽度换行，
                        // 「自定义」按钮跟在网格下面。
                        let cell = 38.0;
                        let count = 1 + ai_icons::all().len();
                        let per_row = ((icon_row.width() / cell).floor() as usize).max(1);
                        let rows = count.div_ceil(per_row);
                        let (grid, _) = ui.allocate_exact_size(
                            Vec2::new(icon_row.width(), rows as f32 * cell),
                            Sense::hover(),
                        );
                        for idx in 0..count {
                            let choice = (idx > 0).then(|| idx - 1);
                            let r = Rect::from_min_size(
                                Pos2::new(
                                    grid.left() + (idx % per_row) as f32 * cell + 3.0,
                                    grid.top() + (idx / per_row) as f32 * cell + 3.0,
                                ),
                                Vec2::splat(32.0),
                            );
                            icon_choice_cell(ui, p, choice, r, &mut changed);
                        }
                        if kit::small_button(ui, "own.common.custom", false) {
                            *note = Some(crate::i18n::tr_owned(
                                "own.legacy.icon_upload_isn_t_wired_up_yet_unverified",
                            ));
                        }
                    } else {
                        let mut x = preview.right() + 48.0;
                        // 「默认」= 名称首字母头像（icon 为空时的回退）
                        icon_choice_cell(
                            ui,
                            p,
                            None,
                            Rect::from_center_size(
                                Pos2::new(x + 16.0, icon_row.center().y),
                                Vec2::splat(32.0),
                            ),
                            &mut changed,
                        );
                        x += 38.0;
                        // DeepSeek / OpenAI / Claude / Gemini / 智谱 / Kimi / MiniMax / MiMo / 混元 / Qwen
                        for i in 0..ai_icons::all().len() {
                            icon_choice_cell(
                                ui,
                                p,
                                Some(i),
                                Rect::from_center_size(
                                    Pos2::new(x + 16.0, icon_row.center().y),
                                    Vec2::splat(32.0),
                                ),
                                &mut changed,
                            );
                            x += 38.0;
                        }
                        let up = Rect::from_min_size(
                            Pos2::new(icon_row.right() - 76.0, icon_row.center().y - 14.0),
                            Vec2::new(76.0, 28.0),
                        );
                        let mut child = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(up)
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        if kit::small_button(&mut child, "own.common.custom", false) {
                            *note = Some(crate::i18n::tr_owned(
                                "own.legacy.icon_upload_isn_t_wired_up_yet_unverified",
                            ));
                        }
                    }
                    ui.add_space(12.0);
                    let (lr, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
                    widgets::text(
                        ui,
                        Pos2::new(lr.left(), lr.top()),
                        "own.common.protocol",
                        12.0,
                        theme::text_muted(),
                    );
                    let mut fmt = p.format.min(FORMAT_LABELS.len() - 1);
                    if kit::segment_control(ui, "ai_provider_format", &mut fmt, &FORMAT_LABELS) {
                        p.format = fmt;
                        changed = true;
                    }
                    ui.add_space(12.0);
                    changed |= headers_field(ui, &mut p.headers);
                });
        });
    changed
}

fn danger_button_width(ui: &Ui, label: &str) -> f32 {
    let g =
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(12.5), Color32::WHITE);
    (g.size().x + 24.0).max(64.0)
}

fn danger_button_at(ui: &mut Ui, rect: Rect, label: &str) -> bool {
    let resp = ui.interact(
        rect,
        ui.scope_id().with(("ai_danger_btn", label)),
        Sense::click(),
    );
    if resp.hovered() {
        ui.painter().rect_filled(
            rect,
            8.0,
            Color32::from_rgba_premultiplied(RED.r(), RED.g(), RED.b(), 18),
        );
    }
    ui.painter().rect_stroke(
        rect,
        8.0,
        Stroke::new(1.0, theme::blend(RED, theme::card_bg(), 0.55)),
        StrokeKind::Inside,
    );
    let g = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(12.5), RED);
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        RED,
    );
    resp.clicked()
}

/// 当前选中供应商的就地编辑卡（rounded-xl 描边玻璃卡 p-4/5，内部纵向 20 间距）。
pub(super) fn provider_editor(
    ui: &mut Ui,
    extra: &mut AiExtra,
    changed: &mut bool,
    note: &mut Option<String>,
    mut commands: &mut Vec<SettingsCommand>,
) {
    let AiExtra {
        providers,
        selected_provider,
        model_query,
        provider_models_open,
        provider_custom_open,
        ..
    } = extra;
    if providers.is_empty() {
        ai_caption(
            ui,
            "own.ai_settings.no_providers_yet_click_add_provider_above_to_create_one",
        );
        return;
    }
    let idx = (*selected_provider).min(providers.len() - 1);
    *selected_provider = idx;
    let mut remove = false;
    egui::Frame::new()
        .fill(theme::glass_surface())
        .stroke(Stroke::new(1.0, theme::divider()))
        .corner_radius(12)
        .inner_margin(egui::Margin::same(20))
        .show(ui, |ui| {
            let width = ui.available_width();
            ui.set_width(width);
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 0.0);
            let p = &mut providers[idx];
            *changed |= label_field(
                ui,
                "own.common.provider_name",
                "own.common.e_g_openai",
                &mut p.name,
                false,
            );
            ui.add_space(20.0);
            let key_hint = if p.has_key() {
                crate::i18n::tr_owned("own.settings-misc.filled_in_only_valid_for_this_session")
            } else {
                crate::i18n::tr_owned("own.legacy.enter_an_api_key_optional")
            };
            *changed |= label_field(ui, "API Key", &key_hint, &mut p.api_key, true);
            ui.add_space(20.0);
            *changed |= label_field(
                ui,
                "URL",
                "https://api.openai.com/v1",
                &mut p.endpoint,
                false,
            );
            ui.add_space(20.0);
            connection_test_row(ui, p, &mut commands);
            ui.add_space(20.0);
            *changed |= models_panel(ui, p, model_query, provider_models_open, idx, commands);
            ui.add_space(20.0);
            *changed |= custom_section(ui, p, provider_custom_open, note);
            ui.add_space(20.0);
            let (row, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::hover());
            let del_label = if p.pending {
                crate::i18n::tr_owned("own.common.cancel_setup")
            } else {
                crate::i18n::tr("PaintDelete", "Delete")
            };
            let del_w = danger_button_width(ui, &del_label);
            let del_rect = Rect::from_min_size(
                Pos2::new(row.left(), row.center().y - 15.0),
                Vec2::new(del_w, 30.0),
            );
            if danger_button_at(ui, del_rect, &del_label) {
                remove = true;
            }
            let save_w = 76.0;
            let save_rect = Rect::from_min_size(
                Pos2::new(row.right() - save_w, row.center().y - 15.0),
                Vec2::new(save_w, 30.0),
            );
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(save_rect)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            if kit::small_button(&mut child, "Save", true) {
                if p.name.trim().is_empty() || p.endpoint.trim().is_empty() {
                    *note = Some(crate::i18n::tr_owned(
                        "own.legacy.enter_the_provider_name_and_url",
                    ));
                } else if let Err(err) = crate::ai::protocol::parse_custom_headers(&p.headers) {
                    // 非法请求头不允许「保存成功」：否则发请求时才报错（V3）。
                    *note = Some(crate::i18n::tr_fmt(
                        "own.settings-misc.invalid_custom_request_headers",
                        &[err],
                    ));
                } else {
                    p.pending = false;
                    *note = saved_note();
                    *changed = true;
                }
            }
        });
    if remove {
        providers.remove(idx);
        *selected_provider = 0;
        *note = Some(crate::i18n::tr_owned(
            "own.legacy.provider_removed_from_local_settings",
        ));
        *changed = true;
    }
}

/// 供应商保存校验通过后的反馈内容。
///
/// 单独收口，避免成功 Toast 和 `pending` / `changed` 状态在后续重构中漂移。
fn saved_note() -> Option<String> {
    Some(crate::i18n::tr_owned("own.common.saved"))
}

#[cfg(test)]
mod tests {
    use super::saved_note;

    #[test]
    fn provider_save_feedback_is_non_empty() {
        assert!(saved_note().is_some_and(|note| !note.trim().is_empty()));
    }
}
