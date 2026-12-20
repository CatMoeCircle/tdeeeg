//! 设置二级页：账号与语言（编辑资料 / 语言）。
//!
//! 两页同用 「页头 p-4 + 内容 p-6」框架：页头 = 36px 返回圆钮 + 18px 标题 +
//! 右侧动作（编辑资料：保存；语言：刷新）；内容区自上而下是「大写小标题 + 发丝线 +
//! rounded-xl 玻璃卡」的区块，区块之间 pb-8 + space-y-6（Tailwind px 当 pt）。
//!
//! 没有的区块（状态 / 注册时间 / 两步验证 / 隐私入口 / 退出登录 / 自动回复 /
//! 当前语言标签 / 语言包下载进度条 / 取消按钮。
//!
//! 资料、用户名、生日、头像、个人频道与 Telegram Business 动作通过 SettingsCommand 交给 App；
//! 短信验证与语言包接口仍未接入，保留信息提示或本地草稿。

use eframe::egui::{
    self, Align, Color32, FontId, Layout, Margin, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::i18n::I18n;
use crate::settings::account::{AccountExtra, DraftPhase, ProfileDraft};
use crate::settings::{LangPackInfo, Settings};
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::avatars;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit::{self as kit, PageOutcome, SettingsCommand};
use crate::ui::components::sticker;
use crate::ui::components::widgets;
use crate::ui::pages::settings_page::LanguageAction;

// ── 布局常量───────────────────────

/// 内容区边距。
const CONTENT_PAD: f32 = 24.0;
/// 区块底部留白。
const SECTION_PB: f32 = 32.0;
/// 个人简介字数上限（getOption('bio_length_max')，默认 70）。
const BIO_MAX: usize = 70;
/// 危险色：与 settings_kit::danger_row 同色（theme 没有危险色函数）。
const DANGER: Color32 = Color32::from_rgb(0xd5, 0x49, 0x41);

// ── 静态选项表 ─────────────────────────────────────────────

/// 星期几的当前语言文案（语言包没有独立的星期 key，走自有文案表）。
fn week_day(index: usize) -> String {
    match index {
        0 => crate::i18n::tr_owned("own.legacy.monday_792c34e7"),
        1 => crate::i18n::tr_owned("own.legacy.tuesday_8f03441d"),
        2 => crate::i18n::tr_owned("own.legacy.wednesday_25455673"),
        3 => crate::i18n::tr_owned("own.legacy.thursday_18f1fd9e"),
        4 => crate::i18n::tr_owned("own.legacy.friday_4344fc13"),
        5 => crate::i18n::tr_owned("own.legacy.saturday_f0c6199a"),
        _ => crate::i18n::tr_owned("own.legacy.sunday_c3405710"),
    }
}

// ── 页框架（页头 p-4 border-b + 内容 p-6）─────────────

/// 内容滚动区。页头遮罩/滚动穿头由 kit::page_body 统一处理。
fn page_body(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    kit::page_body(ui, ("settings_account_scroll", id), |ui| {
        egui::Frame::new()
            .inner_margin(Margin::same(CONTENT_PAD as i8))
            .show(ui, add);
    });
}

/// 区块小标题：12px 大写字 + 后面接一条发丝线。
fn section_header(ui: &mut Ui, label: &str, lock: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::hover());
    // 小标题同样走 tr_owned（这里不走 widgets::text，是自绘大写字）。
    let text = crate::i18n::tr_owned(label).to_uppercase();
    let g = ui
        .painter()
        .layout_no_wrap(text, FontId::proportional(12.0), theme::text_muted());
    let w = g.size().x;
    ui.painter().galley(
        Pos2::new(rect.left(), rect.center().y - g.size().y * 0.5),
        g,
        theme::text_muted(),
    );
    let mut x = rect.left() + w + 10.0;
    if lock {
        icons::paint(
            ui,
            Icon::Lock,
            Rect::from_center_size(Pos2::new(x + 7.0, rect.center().y), Vec2::splat(14.0)),
            theme::text_muted(),
        );
        x += 20.0;
    }
    let line = Rect::from_min_max(
        Pos2::new(x, rect.center().y),
        Pos2::new(rect.right(), rect.center().y + 1.0),
    );
    ui.painter().rect_filled(line, 0.0, theme::divider());
    ui.add_space(20.0);
}

/// 区块结尾：pb-8 留白。
///
/// 区块分隔由下一个 `section_header` 的「标题 + 发丝线」承担，不画整宽分隔线。
fn section_end(ui: &mut Ui) {
    ui.add_space(SECTION_PB);
}

/// p-4 的玻璃卡片。
fn padded_card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    kit::card(ui, |ui| {
        egui::Frame::new()
            .inner_margin(Margin::same(16))
            .show(ui, add)
            .inner
    })
}

// ── 输入框───────────────

/// 圆角单行输入框，返回内容是否变化。
fn inline_field(ui: &mut Ui, rect: Rect, hint: &str, value: &mut String, font: f32) -> bool {
    // 占位提示是自绘 hint_text，不会自动 tr_owned（AGENTS §7.1）。
    let hint = crate::i18n::tr_owned(hint);
    ui.painter().rect_filled(rect, 8.0, theme::card_bg());
    ui.painter().rect_stroke(
        rect,
        8.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let inner = rect.shrink2(Vec2::new(12.0, 8.0));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    child
        .add(
            egui::TextEdit::singleline(value)
                .frame(egui::Frame::NONE)
                .margin(Margin::same(0))
                .hint_text(hint)
                .font(FontId::proportional(font))
                .desired_width(inner.width()),
        )
        .changed()
}

/// 标签在上、输入框在下的一栏，返回内容是否变化。
fn label_input(ui: &mut Ui, label: &str, hint: &str, value: &mut String) -> bool {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 56.0), Sense::hover());
    widgets::text(ui, rect.min, label, 12.0, theme::text_muted());
    let field = Rect::from_min_size(
        Pos2::new(rect.left(), rect.top() + 20.0),
        Vec2::new(width, 36.0),
    );
    inline_field(ui, field, hint, value, 14.0)
}

/// 页头右侧的次要文字动作，返回是否点击。
fn header_text_button(ui: &mut Ui, icon: Option<Icon>, label: &str) -> bool {
    let g = ui.painter().layout_no_wrap(
        crate::i18n::tr_owned(label),
        FontId::proportional(12.0),
        theme::text_muted(),
    );
    let icon_w = if icon.is_some() { 20.0 } else { 0.0 };
    let w = g.size().x + icon_w + 24.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 32.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 8.0, theme::list_hover());
    }
    let content_w = g.size().x + icon_w;
    let mut x = rect.center().x - content_w * 0.5;
    if let Some(icon) = icon {
        icons::paint(
            ui,
            icon,
            Rect::from_center_size(Pos2::new(x + 7.0, rect.center().y), Vec2::splat(14.0)),
            theme::text_muted(),
        );
        x += icon_w;
    }
    ui.painter().galley(
        Pos2::new(x, rect.center().y - g.size().y * 0.5),
        g,
        theme::text_muted(),
    );
    resp.clicked()
}

/// 卡片内的文字动作（生日「编辑 / 收起」），返回是否点击。
fn card_text_action(ui: &mut Ui, rect: Rect, label: &str, color: Color32) -> bool {
    let g = ui.painter().layout_no_wrap(
        crate::i18n::tr_owned(label),
        FontId::proportional(14.0),
        color,
    );
    let resp = ui.interact(
        rect,
        ui.scope_id()
            .with(("card_text_action", crate::i18n::tr_owned(label))),
        Sense::click(),
    );
    if resp.hovered() {
        ui.painter().rect_filled(rect, 8.0, theme::list_hover());
    }
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        color,
    );
    resp.clicked()
}

// ── 卡片导航行──

/// 只有 20px 图标的卡片导航行，返回是否点击。
fn nav_card(ui: &mut Ui, icon: Icon, title: &str, subtitle: &str) -> bool {
    nav_card_inner(ui, icon, title, subtitle)
}

/// 左侧是 40px 频道头像的卡片导航行（个人主页频道），返回是否点击。
///
/// 头像走 `avatars::paint`：有 `chat.photo` 画真实照片，没有才退回渐变 + 首字母
fn nav_card_channel(
    ui: &mut Ui,
    channel: &crate::settings::account::PersonalChatCandidate,
    subtitle: &str,
) -> bool {
    let title = if channel.title.trim().is_empty() {
        crate::i18n::tr_owned("own.web.not_set_55a04b58")
    } else {
        channel.title.clone()
    };
    let mut clicked = false;
    kit::card(ui, |ui| {
        let (rect, resp) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 70.0), Sense::click());
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect.shrink(1.0), 11.0, theme::list_hover());
        }
        let x = rect.left() + 16.0;
        crate::ui::components::avatars::paint(
            ui,
            Rect::from_min_size(Pos2::new(x, rect.center().y - 20.0), Vec2::splat(40.0)),
            &title,
            channel.accent,
            channel.photo.as_ref(),
            100,
            false,
            crate::tdlib::queue::Priority::High,
        );
        let text_x = x + 40.0 + 12.0;
        let text_max = (rect.right() - 16.0 - 8.0 - text_x).max(40.0);
        widgets::paint_truncated(
            ui,
            Pos2::new(text_x, rect.center().y - 20.0),
            &title,
            14.0,
            theme::text_primary(),
            text_max,
        );
        widgets::paint_truncated(
            ui,
            Pos2::new(text_x, rect.center().y + 1.0),
            subtitle,
            12.0,
            theme::text_muted(),
            text_max,
        );
        icons::paint(
            ui,
            Icon::ChevronRight,
            Rect::from_center_size(
                Pos2::new(rect.right() - 16.0 - 8.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            theme::text_muted(),
        );
        clicked = resp.clicked();
    });
    clicked
}

fn nav_card_inner(ui: &mut Ui, icon: Icon, title: &str, subtitle: &str) -> bool {
    let mut clicked = false;
    kit::card(ui, |ui| {
        let width = ui.available_width();
        // 左侧 20 图标（16 边距 + 20）+ 12 间距 = 48；右侧 chevron 留 40。
        // 标题 / 副标题自动换行，行高随内容增长（长副标题不再溢出右边界）。
        let text_max = (width - 48.0 - 40.0).max(60.0);
        let title_g = widgets::wrap_galley(ui, title, 14.0, theme::text_primary(), text_max);
        let subtitle_g = widgets::wrap_galley(ui, subtitle, 12.0, theme::text_muted(), text_max);
        let text_h = title_g.size().y + 2.0 + subtitle_g.size().y;
        let height = (text_h + 28.0).max(70.0);
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect.shrink(1.0), 11.0, theme::list_hover());
        }
        let mut x = rect.left() + 16.0;
        icons::paint(
            ui,
            icon,
            Rect::from_center_size(Pos2::new(x + 10.0, rect.center().y), Vec2::splat(20.0)),
            theme::text_muted(),
        );
        x += 20.0 + 12.0;
        let top = rect.center().y - text_h * 0.5;
        widgets::paint_wrapped(ui, Pos2::new(x, top), &title_g, theme::text_primary());
        widgets::paint_wrapped(
            ui,
            Pos2::new(x, top + title_g.size().y + 2.0),
            &subtitle_g,
            theme::text_muted(),
        );
        icons::paint(
            ui,
            Icon::ChevronRight,
            Rect::from_center_size(
                Pos2::new(rect.right() - 16.0 - 8.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            theme::text_muted(),
        );
        clicked = resp.clicked();
    });
    clicked
}

// ── 文案 ────────────────────────────────────────────────────

/// 自动换行的说明段落。
fn paragraph(ui: &mut Ui, text: &str, size: f32, color: Color32) {
    let text = crate::i18n::tr_owned(text);
    let width = ui.available_width();
    let g = ui
        .painter()
        .layout(text, FontId::proportional(size), color, width);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, g.size().y), Sense::hover());
    ui.painter().galley(rect.min, g, color);
}

/// 居中空态文案。
fn empty_state(ui: &mut Ui, text: &str) {
    let text = crate::i18n::tr_owned(text);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 96.0), Sense::hover());
    let g = ui
        .painter()
        .layout_no_wrap(text, FontId::proportional(14.0), theme::text_muted());
    ui.painter().galley(
        Pos2::new(
            rect.center().x - g.size().x * 0.5,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        theme::text_muted(),
    );
}

// ── 编辑资料页的数据小工具 ─────────────────────────────────

fn draft_mut(extra: &mut AccountExtra) -> &mut ProfileDraft {
    extra.draft.get_or_insert_with(ProfileDraft::default)
}

fn full_name_of(draft: &ProfileDraft) -> String {
    let joined = format!("{} {}", draft.first_name.trim(), draft.last_name.trim());
    let name = joined.trim().to_owned();
    if name.is_empty() {
        // fallback：t('editProfile.me')
        crate::i18n::tr_owned("own.web.me_34f201bc")
    } else {
        name
    }
}

fn birthday_display(extra: &AccountExtra) -> String {
    let raw = extra.birthday.trim();
    if raw.is_empty() {
        return crate::i18n::tr_owned("own.web.not_set_55a04b58");
    }
    if extra.birthday_hide_year && raw.chars().count() > 5 {
        raw.chars().skip(5).collect()
    } else {
        raw.to_owned()
    }
}

/// 营业时间预览。
fn hours_preview(extra: &AccountExtra) -> String {
    if !extra.hours_enabled {
        return crate::i18n::tr_owned("own.web.not_set_55a04b58");
    }
    for (index, on) in extra.hours_days_enabled.iter().enumerate() {
        if *on {
            let start = extra.hours_start.get(index).cloned().unwrap_or_default();
            let end = extra.hours_end.get(index).cloned().unwrap_or_default();
            return format!("{} {} - {}", week_day(index), start, end);
        }
    }
    crate::i18n::tr_owned("own.web.not_set_55a04b58")
}

/// 头像底色选择（8 个主题色圆点），返回是否切换。
fn accent_swatches(ui: &mut Ui, selected: &mut usize) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        // 与无头像用户头像同一套 7 个内置渐变
        for index in 0..theme::AVATAR_GRADIENTS.len() {
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
            let center = rect.center();
            widgets::avatar_gradient_fill(
                ui,
                Rect::from_center_size(center, Vec2::splat(26.0)),
                index,
                100,
            );
            if *selected == index {
                ui.painter()
                    .circle_stroke(center, 15.5, Stroke::new(2.0, theme::text_primary()));
            }
            if resp.clicked() && *selected != index {
                *selected = index;
                changed = true;
            }
        }
    });
    changed
}

/// 营业时间的一天：开关 + 起止时间（行内面板用）。
fn business_day_row(
    ui: &mut Ui,
    label: &str,
    day: usize,
    extra: &mut AccountExtra,
    changed: &mut bool,
) {
    ui.push_id(("biz_day", day), |ui| {
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 46.0), Sense::hover());
        widgets::text(
            ui,
            Pos2::new(rect.left() + 16.0, rect.center().y - 8.0),
            label,
            13.5,
            theme::text_primary(),
        );
        let switch_rect = Rect::from_center_size(
            Pos2::new(rect.right() - 16.0 - 19.0, rect.center().y),
            Vec2::new(38.0, 22.0),
        );
        {
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(switch_rect)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            if widgets::switch(&mut child, &mut extra.hours_days_enabled[day]).clicked() {
                *changed = true;
            }
        }
        if extra.hours_days_enabled[day] {
            let start_rect = Rect::from_min_size(
                Pos2::new(rect.left() + 88.0, rect.center().y - 13.0),
                Vec2::new(68.0, 26.0),
            );
            let end_rect = Rect::from_min_size(
                Pos2::new(rect.left() + 176.0, rect.center().y - 13.0),
                Vec2::new(68.0, 26.0),
            );
            if time_button(
                ui,
                ui.make_persistent_id(("biz_time_start", day)),
                start_rect,
                &mut extra.hours_start[day],
            ) {
                *changed = true;
            }
            widgets::text(
                ui,
                Pos2::new(start_rect.right() + 8.0, rect.center().y - 8.0),
                "-",
                13.0,
                theme::text_faint(),
            );
            if time_button(
                ui,
                ui.make_persistent_id(("biz_time_end", day)),
                end_rect,
                &mut extra.hours_end[day],
            ) {
                *changed = true;
            }
        } else {
            widgets::text(
                ui,
                Pos2::new(rect.left() + 88.0, rect.center().y - 8.0),
                "BusinessHoursDayClosed",
                12.5,
                theme::text_faint(),
            );
        }
    });
}

fn birthday_picker_state(value: &str) -> crate::ui::components::date_picker::DatePickerState {
    // 生日存的是 YYYY-MM-DD（可能为空）：解析失败就退回今天。
    let at = crate::data::calendar::parse_local(value.trim(), "00:00")
        .or_else(|| crate::data::calendar::make_local(2000, 1, 1, 0, 0))
        .unwrap_or(0);
    crate::ui::components::date_picker::DatePickerState::from_timestamp(at)
}

/// 营业时间的 HH:MM 字段：点击弹出时间滚轮浮层（复用 `date_picker::time_popup`）。
fn time_button(ui: &mut Ui, id: egui::Id, rect: Rect, value: &mut String) -> bool {
    let mut changed = false;
    let open = ui.data(|data| data.get_temp::<bool>(id)).unwrap_or(false);
    let response = ui.interact(rect, id.with("field"), Sense::click());
    ui.painter().rect(
        rect,
        8.0,
        if response.hovered() {
            theme::list_hover()
        } else {
            theme::composer_surface()
        },
        Stroke::new(1.0, theme::divider()),
        egui::StrokeKind::Inside,
    );
    widgets::text(
        ui,
        Pos2::new(rect.left() + 8.0, rect.center().y - 8.0),
        if value.trim().is_empty() {
            "HH:MM"
        } else {
            value
        },
        13.0,
        theme::text_primary(),
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if response.clicked() {
        ui.data_mut(|data| data.insert_temp(id, !open));
    }
    if open {
        let minutes = parse_business_time(value).unwrap_or(9 * 60);
        let mut hour = minutes / 60;
        let mut minute = minutes % 60;
        let edit = crate::ui::components::date_picker::time_popup(
            ui,
            id,
            &mut hour,
            &mut minute,
            rect,
            false,
        );
        if let Some(edit) = edit {
            if matches!(edit, crate::ui::components::date_picker::TimeEdit::Value) {
                *value = format!("{hour:02}:{minute:02}");
                changed = true;
            }
            ui.data_mut(|data| data.insert_temp(id, false));
        }
    }
    changed
}

fn parse_business_time(value: &str) -> Option<i32> {
    let mut parts = value.trim().split(':');
    let hour = parts.next()?.parse::<i32>().ok()?;
    let minute = parts.next()?.parse::<i32>().ok()?;
    if parts.next().is_some() || !(0..24).contains(&hour) || !(0..60).contains(&minute) {
        return None;
    }
    Some(hour * 60 + minute)
}

fn business_time_zone_id(extra: &AccountExtra) -> String {
    let time_zone = extra.hours_timezone.trim();
    if time_zone.is_empty() {
        "Asia/Shanghai".to_owned()
    } else {
        time_zone.to_owned()
    }
}

/// 将周一至周日的 HH:MM 草稿转换为 TDLib 的周分钟区间。
fn business_hours_intervals(extra: &AccountExtra) -> Result<Vec<(i32, i32)>, String> {
    if !extra.hours_enabled {
        return Ok(Vec::new());
    }
    let mut intervals = Vec::new();
    for day in 0..7usize {
        if !extra.hours_days_enabled[day] {
            continue;
        }
        let start =
            parse_business_time(extra.hours_start.get(day).map(String::as_str).unwrap_or(""))
                .ok_or_else(|| {
                    crate::i18n::tr_owned(
                        "own.settings-account.pening_time_for_must_be_in_hh_mm_f_6863dc7d",
                    )
                    .replacen("{}", &week_day(day), 1)
                })?;
        let end = parse_business_time(extra.hours_end.get(day).map(String::as_str).unwrap_or(""))
            .ok_or_else(|| {
            crate::i18n::tr_owned(
                "own.settings-account.losing_time_for_must_be_in_hh_mm_f_592dd1a4",
            )
            .replacen("{}", &week_day(day), 1)
        })?;
        if start == end {
            return Err(crate::i18n::tr_owned(
                "own.settings-account.pening_and_closing_time_for_must_b_68161c61",
            )
            .replacen("{}", &week_day(day), 1));
        }
        let start = day as i32 * 1440 + start;
        let end = day as i32 * 1440 + end;
        if end > start {
            intervals.push((start, end));
        } else if day < 6 {
            intervals.push((start, (day as i32 + 1) * 1440 + end % 1440));
        } else {
            // 周日跨夜：拆成周末尾段与下一周开头。
            intervals.push((start, 7 * 1440));
            intervals.push((0, end % 1440));
        }
    }
    intervals.sort_by_key(|interval| interval.0);
    Ok(intervals)
}

// ── 弹窗内容（ModalDialog + EditProfileSettings 里的各 Dialog）────────

/// 弹窗里居中的说明段落。
fn centered_paragraph(ui: &mut Ui, text: &str, size: f32, color: Color32) {
    let width = ui.available_width();
    let mut job = egui::text::LayoutJob::simple(
        crate::i18n::tr_owned(text),
        FontId::proportional(size),
        color,
        width,
    );
    job.halign = Align::Center;
    let g = ui.painter().layout_job(job);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, g.size().y), Sense::hover());
    // halign=Center 的 galley 以 x=0 为中线排布（rect.min.x 可能为负），
    // 必须把绘制原点放在控件水平中心，否则整段文字会向左偏出弹窗。
    ui.painter()
        .galley(Pos2::new(rect.center().x, rect.top()), g, color);
}

/// 信息弹窗：
/// 160pt TGS 插图 + 居中说明 + 「知道了」主按钮。返回是否应关闭。
fn info_modal(
    ui: &Ui,
    id: &str,
    title: &str,
    tgs_path: &str,
    fallback_icon: Icon,
    message: &str,
) -> bool {
    let mut understood = false;
    let out = kit::modal_dialog(
        ui.ctx(),
        id,
        title,
        448.0,
        |ui| {
            ui.with_layout(Layout::top_down(Align::Center), |ui| {
                if !sticker::asset(ui, tgs_path, 150.0) {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(160.0), Sense::hover());
                    ui.painter()
                        .circle_filled(rect.center(), 56.0, theme::brand_softer());
                    icons::paint(
                        ui,
                        fallback_icon,
                        Rect::from_center_size(rect.center(), Vec2::splat(56.0)),
                        theme::brand(),
                    );
                }
                ui.add_space(10.0);
                centered_paragraph(ui, message, 14.0, theme::text_muted());
                ui.add_space(10.0);
                if kit::button(ui, &crate::i18n::tr("OK", "OK"), true) {
                    understood = true;
                }
            });
        },
        None::<fn(&mut Ui) -> kit::ModalChoice>,
    );
    out.closed || out.primary || understood
}

/// 个人频道弹窗内容：
///
/// 1. 顶部说明（无对应界面 → 自有中文）
/// 灰圆底 + Ban → `SetPersonalChat(0)`）
/// 3. 加载中 → 加载文案；空列表 → 空态（`lng_settings_channel_no_yet`
/// 4. 逐条：**36px 圆头像 + 频道标题 + 选中✓**。
///
/// 这里**没有**「输入 @ 频道用户名」的输入框：候选只来自 `getSuitablePersonalChats`
/// （服务端只返回自己有权限的频道），手输用户名等于能挂别人的频道。
fn personal_chat_picker(
    ui: &mut Ui,
    extra: &mut AccountExtra,
    changed: &mut bool,
    commands: &mut Vec<SettingsCommand>,
    close: &mut bool,
) {
    // `editProfile.personalChatPick` 无对应语言包文案；用 own.web.* 显式 key。
    paragraph(
        ui,
        "own.web.choose_a_channel_to_show_at_the_to_1f854fc3",
        13.0,
        theme::text_muted(),
    );
    ui.add_space(8.0);

    if widgets::avatar_row(
        ui,
        "personal_chat_remove",
        widgets::RowLeading::Icon(Icon::Ban),
        &crate::i18n::tr("EditProfileChannelHide", "EditProfileChannelHide"),
        false,
    )
    .clicked()
    {
        extra.select_personal_chat(0);
        *changed = true;
        *close = true;
        commands.push(SettingsCommand::SetPersonalChannelId(0));
    }
    ui.add_space(8.0);

    if extra.personal_chats_loading {
        centered_paragraph(
            ui,
            &crate::i18n::tr_owned("own.web.loading_channels_de0946f8"),
            13.0,
            theme::text_muted(),
        );
        return;
    }
    if extra.personal_chat_candidates.is_empty() {
        // `:16-17` lng_settings_channel_no_yet（禁止复用 lng_* → 自有中文）。
        empty_state(
            ui,
            "own.settings-account.ou_don_t_have_any_public_channels_208933d4",
        );
        return;
    }

    // 逐条：头像 + 标题 + 选中勾。候选来自服务端 id 列表，行内不再显示 @用户名。
    // 标题还没从 `getChat` 回来（title 为空）的行先不画，底部继续显示加载行：
    // 既不闪一排空行，也不会把内部 chat id 当标题漏给用户。
    let rows: Vec<crate::settings::account::PersonalChatCandidate> =
        extra.personal_chat_candidates.clone();
    let mut unresolved = 0usize;
    for row in rows {
        let title = row.title.trim();
        if title.is_empty() {
            unresolved += 1;
            continue;
        }
        let selected = extra.is_personal_chat_selected(row.chat_id);
        // 频道名称下方显示订阅者数量（语义；数字用资料页同一套
        // `fmt_count`，避免出现 1,234 / 1.234 两种写法）。
        let subscribers = row.subscribers.map(subscribers_text);
        if widgets::avatar_row_with_subtitle(
            ui,
            &format!("personal_chat:{}", row.chat_id),
            widgets::RowLeading::Avatar {
                title: &row.title,
                accent: row.accent,
                photo: row.photo.as_ref(),
            },
            &row.title,
            subscribers.as_deref(),
            selected,
        )
        .clicked()
        {
            extra.select_personal_chat(row.chat_id);
            *changed = true;
            *close = true;
            commands.push(SettingsCommand::SetPersonalChannelId(row.chat_id));
        }
        ui.add_space(8.0);
    }
    if unresolved > 0 {
        centered_paragraph(
            ui,
            &crate::i18n::tr_owned("own.web.loading_channels_de0946f8"),
            13.0,
            theme::text_muted(),
        );
    }
}

// ── 编辑资料──────────────────

// ── Premium 门禁──────────

/// 该项是否被 Telegram Premium 锁住：非会员点击只弹订阅提示、不打开面板。
/// 「N 订阅者」文案：千位用空格分组（如 `4 204 订阅者`）。
fn subscribers_text(count: i32) -> String {
    let digits = count.max(0).to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            grouped.push(' ');
        }
        grouped.push(ch);
    }
    format!(
        "{} {}",
        grouped,
        crate::i18n::tr_owned("ChannelSubscribers")
    )
}

fn premium_locked(premium: bool) -> bool {
    !premium
}

/// Premium 订阅提示文案。
///
/// /// this setting.") + `lng_todo_premium_link`；本仓库不使用外部客户端的 `lng_*` 键；
/// 没有这条界面文案，所以正文走自有中文 `tr_owned`，只有「Telegram Premium」
/// 这个专有名取 真实 key `TelegramPremium`（Resources.xml）。
fn premium_required_toast() -> String {
    // 模板串必须先翻译模板、再替换占位符：渲染后的整句查不到表项。
    crate::i18n::tr_owned("订阅 {} 才能使用此设置。").replacen(
        "{}",
        &crate::i18n::tr("TelegramPremium", "Telegram Premium"),
        1,
    )
}

/// 编辑资料页。
///
/// `premium` = 当前账号是否 Telegram Premium 会员。只给「营业时间」「位置」两条加了
/// 会员门禁（非会员点击弹订阅提示后 return，不打开弹窗）；「聊天机器人」没有门禁
/// 因此不读这个参数。
pub fn edit_profile_page(
    ui: &mut Ui,
    settings: &mut Settings,
    photo: Option<&crate::store::models::AvatarPhoto>,
    premium: bool,
) -> PageOutcome {
    let mut out = PageOutcome::default();
    let mut changed = false;
    let mut note: Option<String> = None;
    let mut birthday_dirty = false;

    // 进入本页时把 profile 复制一份成草稿：保存 = 写回 profile。
    // 这里建的只是占位草稿（进页面那一帧可能还没收到 getMe / userFullInfo）：不算「已回填」，
    // App 收到资料后由 AccountExtra::hydrate_draft 覆盖；用户改过之后才不再被覆盖。
    if settings.account_extra.draft.is_none() {
        settings.account_extra.draft = Some(ProfileDraft {
            first_name: settings.profile.first_name.clone(),
            last_name: settings.profile.last_name.clone(),
            username: settings.profile.username.clone(),
            bio: settings.profile.bio.clone(),
        });
    }

    // 页头：返回 + 标题 + 保存（只有头部保存按钮，没有取消）
    let mut save = false;
    out.back = kit::page_header(
        ui,
        &crate::i18n::tr("AccountSettings", "AccountSettings"),
        |right| {
            save = kit::button(right, &crate::i18n::tr("Save", "Save"), true);
        },
    );

    page_body(ui, "edit-profile", |ui| {
        // ── A. 用户信息：头像 + 上传 + 名字 / 姓氏 ─────────────
        section_header(
            ui,
            &crate::i18n::tr("EditAccountInfoHeader", "EditAccountInfoHeader"),
            false,
        );
        padded_card(ui, |ui| {
            let width = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 124.0), Sense::hover());
            let (full_name, accent) = {
                let draft = settings.account_extra.draft.clone().unwrap_or_default();
                (
                    full_name_of(&draft),
                    settings.account_extra.avatar_accent as u8,
                )
            };
            // 左列：80px 头像 + 上传按钮（flex flex-col items-center gap-3）
            let avatar_rect = Rect::from_min_size(rect.min, Vec2::splat(80.0));
            // 真实头像优先（getMe 的 profile_photo），没有才退回渐变 + 首字母
            crate::ui::components::avatars::paint(
                ui,
                avatar_rect,
                &full_name,
                accent,
                photo,
                100,
                false,
                crate::tdlib::queue::Priority::High,
            );
            let button = Rect::from_min_size(
                Pos2::new(avatar_rect.center().x - 32.0, avatar_rect.bottom() + 12.0),
                Vec2::new(64.0, 28.0),
            );
            if kit::action_button_at(
                ui,
                button,
                "edit_profile_upload",
                "own.web.upload_a977650d",
                true,
            ) {
                settings.account_extra.avatar_editor_open = true;
            }
            // 点卡片里的头像也打开头像弹窗（上传按钮与头像都可点）。
            let avatar_resp = ui.interact(
                avatar_rect,
                ui.scope_id().with("edit_profile_avatar_open"),
                Sense::click(),
            );
            if avatar_resp.clicked() {
                settings.account_extra.avatar_editor_open = true;
            }
            // 右列：名字 / 姓氏（gap-3）
            let fields =
                Rect::from_min_max(Pos2::new(avatar_rect.right() + 24.0, rect.top()), rect.max);
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(fields)
                    .layout(Layout::top_down(Align::Min)),
            );
            {
                let draft = draft_mut(&mut settings.account_extra);
                let mut edited = label_input(
                    &mut child,
                    &crate::i18n::tr("FirstNameSmall", "FirstNameSmall"),
                    "FirstNameSmall",
                    &mut draft.first_name,
                );
                child.add_space(12.0);
                edited |= label_input(
                    &mut child,
                    &crate::i18n::tr("LastNameSmall", "LastNameSmall"),
                    "LastNameSmall",
                    &mut draft.last_name,
                );
                // 用户改过表单 → 草稿不再被服务端回包覆盖。
                if edited {
                    settings.account_extra.mark_draft_dirty();
                }
            }
        });
        section_end(ui);

        // ── B. 个人简介 ────────────────────────────────────────
        section_header(
            ui,
            &crate::i18n::tr("EditProfileBio", "EditProfileBio"),
            false,
        );
        padded_card(ui, |ui| {
            let width = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 96.0), Sense::hover());
            let field = Rect::from_min_size(rect.min, Vec2::new(width, 72.0));
            ui.painter().rect_filled(field, 8.0, theme::card_bg());
            ui.painter().rect_stroke(
                field,
                8.0,
                Stroke::new(1.0, theme::divider()),
                StrokeKind::Inside,
            );
            let inner = field.shrink2(Vec2::new(12.0, 8.0));
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(inner)
                    .layout(Layout::top_down(Align::Min)),
            );
            {
                let draft = draft_mut(&mut settings.account_extra);
                let bio_edited = child
                    .add(
                        egui::TextEdit::multiline(&mut draft.bio)
                            .frame(egui::Frame::NONE)
                            .margin(Margin::same(0))
                            .hint_text(crate::i18n::tr("EditProfileBioHint", "写点关于自己..."))
                            .font(FontId::proportional(14.0))
                            .desired_width(inner.width())
                            .desired_rows(3),
                    )
                    .changed();
                if draft.bio.chars().count() > BIO_MAX {
                    draft.bio = draft.bio.chars().take(BIO_MAX).collect();
                }
                // 用户敲过简介 → 草稿不再被 TDLib 的增量推送覆盖。
                if bio_edited {
                    settings.account_extra.mark_draft_dirty();
                }
            }
            let len = draft_mut(&mut settings.account_extra).bio.chars().count();
            widgets::text(
                ui,
                Pos2::new(rect.left(), field.bottom() + 8.0),
                &format!("{} / {}", len, BIO_MAX),
                12.0,
                theme::text_muted(),
            );
        });
        section_end(ui);

        // ── C. 手机号码 ────────────────────────────────────────
        section_header(
            ui,
            &crate::i18n::tr("PhoneNumber", "ActionBotDocumentPhone"),
            false,
        );
        let phone = settings.profile.phone.trim().to_owned();
        let phone_title = if phone.is_empty() {
            crate::i18n::tr_owned("own.web.not_set_55a04b58")
        } else {
            phone.clone()
        };
        // 号码展示：`getPhoneNumberInfo` 的权威本地化格式优先，没拿到时用上面的原值
        // （403-422 同顺序：先显示原值，再替换成格式化结果）。
        let has_phone = !settings.profile.phone.trim().is_empty();
        let anonymous = settings.account_extra.phone_is_anonymous;
        let formatted = settings.account_extra.phone_display.trim().to_string();
        let phone_title = if anonymous && has_phone {
            crate::i18n::tr_owned("own.settings-account.nonymous_number_4f11fab8")
        } else if !formatted.is_empty() {
            formatted
        } else {
            phone_title.to_string()
        };
        let phone_note = if anonymous && has_phone {
            crate::i18n::tr_owned("own.settings-account.his_is_an_anonymous_number_change_8fe3cbe8")
        } else {
            crate::i18n::tr_owned("own.web.change_phone_number_in_the_officia_8d76767d")
        };
        if nav_card(ui, Icon::Smartphone, &phone_title, &phone_note) {
            settings.account_extra.phone_open = true;
        }
        section_end(ui);

        // ── D. 用户名 ──────────────────────────────────────────
        section_header(ui, &crate::i18n::tr("Username", "UseProxyUsername"), false);
        let primary = settings
            .profile
            .username
            .trim()
            .trim_start_matches('@')
            .to_owned();
        let active_count =
            settings.account_extra.extra_usernames.len() + usize::from(!primary.is_empty());
        let disabled_count = settings.account_extra.disabled_usernames.len();
        let mut summary = String::new();
        if active_count > 0 {
            summary.push_str(
                &crate::i18n::tr_owned("own.settings-account.active_acd776b9").replacen(
                    "{}",
                    &active_count.to_string(),
                    1,
                ),
            );
        }
        if disabled_count > 0 {
            if !summary.is_empty() {
                summary.push('\u{ff0c}');
            }
            summary.push_str(
                &crate::i18n::tr_owned("own.settings-account.disabled_06f3a7f4").replacen(
                    "{}",
                    &disabled_count.to_string(),
                    1,
                ),
            );
        }
        if summary.is_empty() {
            summary = crate::i18n::tr_owned("own.legacy.you_can_set_multiple_usernames_688d76bc");
        }
        let username_title = if primary.is_empty() {
            crate::i18n::tr_owned("own.legacy.add_a_username_6542be6f")
        } else {
            primary
        };
        if nav_card(ui, Icon::AtSign, &username_title, &summary) {
            settings.account_extra.username_panel_open = true;
        }
        section_end(ui);

        // ── E. 生日 ────────────────────────────────────────────
        section_header(
            ui,
            &crate::i18n::tr("EditProfileBirthdayText", "ProfileBirthday"),
            false,
        );
        padded_card(ui, |ui| {
            let width = ui.available_width();
            let (row, _) = ui.allocate_exact_size(Vec2::new(width, 40.0), Sense::hover());
            icons::paint(
                ui,
                Icon::Cake,
                Rect::from_center_size(
                    Pos2::new(row.left() + 10.0, row.center().y),
                    Vec2::splat(20.0),
                ),
                theme::text_muted(),
            );
            let birthday = birthday_display(&settings.account_extra);
            let birthday_set = !settings.account_extra.birthday.trim().is_empty();
            widgets::text(
                ui,
                Pos2::new(row.left() + 32.0, row.center().y - 8.0),
                &birthday,
                14.0,
                if birthday_set {
                    theme::text_primary()
                } else {
                    theme::text_muted()
                },
            );
            let label = if settings.account_extra.birthday_panel_open {
                crate::i18n::tr_owned("own.web.collapse_5d581564")
            } else {
                crate::i18n::tr_owned("Edit")
            };
            let g = ui
                .painter()
                .layout_no_wrap(label, FontId::proportional(14.0), theme::brand());
            let action_w = g.size().x + 24.0;
            let action = Rect::from_min_size(
                Pos2::new(row.right() - action_w, row.center().y - 16.0),
                Vec2::new(action_w, 32.0),
            );
            let resp = ui.interact(
                action,
                ui.scope_id().with("birthday_toggle"),
                Sense::click(),
            );
            if resp.hovered() {
                ui.painter().rect_filled(action, 8.0, theme::brand_softer());
            }
            ui.painter().galley(
                Pos2::new(
                    action.center().x - g.size().x * 0.5,
                    action.center().y - g.size().y * 0.5,
                ),
                g,
                theme::brand(),
            );
            if resp.clicked() {
                if settings.account_extra.birthday_panel_open && birthday_dirty {
                    out.commands.push(SettingsCommand::SetBirthdate(
                        settings.account_extra.birthday.clone(),
                    ));
                    birthday_dirty = false;
                }
                settings.account_extra.birthday_panel_open =
                    !settings.account_extra.birthday_panel_open;
            }
            if settings.account_extra.birthday_panel_open {
                ui.add_space(12.0);
                let (line, _) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::hover());
                let date_rect = Rect::from_min_size(line.min, Vec2::new(180.0, 34.0));
                // 生日用通用的日期选择器（弹出的日历，不带时间行），不再让人手打 YYYY-MM-DD。
                let open_id = ui.make_persistent_id("birthday-picker-open");
                let open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
                let field = ui.interact(
                    date_rect,
                    ui.scope_id().with("birthday_field"),
                    Sense::click(),
                );
                let field_bg = if field.hovered() {
                    theme::list_hover()
                } else {
                    theme::composer_surface()
                };
                ui.painter().rect(
                    date_rect,
                    8.0,
                    field_bg,
                    Stroke::new(1.0, theme::divider()),
                    egui::StrokeKind::Inside,
                );
                widgets::text(
                    ui,
                    Pos2::new(date_rect.left() + 10.0, date_rect.center().y - 8.0),
                    if birthday_set {
                        settings.account_extra.birthday.as_str()
                    } else {
                        "YYYY-MM-DD"
                    },
                    14.0,
                    if birthday_set {
                        theme::text_primary()
                    } else {
                        theme::text_muted()
                    },
                );
                if field.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if field.clicked() {
                    ui.data_mut(|d| d.insert_temp(open_id, !open));
                }
                if open {
                    let mut picker = birthday_picker_state(&settings.account_extra.birthday);
                    let popup_id = ui.make_persistent_id("birthday-date-popup");
                    if let Some(at) = crate::ui::components::date_picker::date_popup(
                        ui,
                        popup_id,
                        &mut picker,
                        date_rect,
                    ) {
                        settings.account_extra.birthday = crate::data::calendar::date_value(at);
                        changed = true;
                        birthday_dirty = true;
                        ui.data_mut(|d| d.insert_temp(open_id, false));
                    }
                }
                let switch_rect = Rect::from_center_size(
                    Pos2::new(date_rect.right() + 16.0 + 19.0, line.center().y),
                    Vec2::new(38.0, 22.0),
                );
                {
                    let mut child = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(switch_rect)
                            .layout(Layout::left_to_right(Align::Center)),
                    );
                    if widgets::switch(&mut child, &mut settings.account_extra.birthday_hide_year)
                        .clicked()
                    {
                        changed = true;
                        birthday_dirty = true;
                    }
                }
                widgets::text(
                    ui,
                    Pos2::new(switch_rect.right() + 8.0, line.center().y - 8.0),
                    &crate::i18n::tr("DateOfBirthHideYear", "DateOfBirthHideYear"),
                    14.0,
                    theme::text_muted(),
                );
                if birthday_set {
                    let delete = Rect::from_min_size(
                        Pos2::new(line.right() - 92.0, line.center().y - 16.0),
                        Vec2::new(92.0, 32.0),
                    );
                    if card_text_action(
                        ui,
                        delete,
                        &crate::i18n::tr("EditProfileBirthdayRemove", "EditProfileBirthdayRemove"),
                        DANGER,
                    ) {
                        settings.account_extra.birthday.clear();
                        changed = true;
                        birthday_dirty = false;
                        out.commands
                            .push(SettingsCommand::SetBirthdate(String::new()));
                    }
                }
            }
        });
        section_end(ui);

        // ── F. 个人主页频道 ────────────────────────────────────
        section_header(
            ui,
            &crate::i18n::tr("EditProfileChannelTitle", "EditProfileChannelTitle"),
            false,
        );
        // 有选中频道 → 频道真实头像 + 频道标题；没设置 → 灰喇叭 + 「未设置」
        // （230-248：personalChat 有值画 Avatar，否则画灰圆底 Megaphone）。
        let card = settings.account_extra.personal_channel.clone();
        let clicked = match &card {
            Some(channel) if !channel.title.trim().is_empty() => nav_card_channel(
                ui,
                channel,
                "own.web.shown_at_the_top_of_your_profile_p_64aa7d73",
            ),
            _ => nav_card(
                ui,
                Icon::Megaphone,
                "own.web.not_set_55a04b58",
                "own.web.shown_at_the_top_of_your_profile_p_64aa7d73",
            ),
        };
        if clicked {
            settings.account_extra.channel_panel_open = true;
        }
        section_end(ui);

        // ── G. 营业时间（Premium 专属）────────────────────────
        // 标题带锁图标，非会员点击
        // openBusinessHoursPopup() 弹订阅提示后 return，面板不打开（:692-700）。
        section_header(ui, "BusinessHours", true);
        let hours_title = hours_preview(&settings.account_extra);
        if nav_card(ui, Icon::Sun, &hours_title, "BusinessHoursInfo") {
            if premium_locked(premium) {
                crate::ui::components::toast::warning(premium_required_toast());
            } else {
                settings.account_extra.hours_panel_open = true;
            }
        }
        section_end(ui);

        // ── H. 位置（Premium 专属）─────────────────────────────
        // 标题带锁图标（:284），非会员点击 openLocationPopup() 同样 toast 后 return（:710-718）。
        section_header(ui, "ChatLocation", true);
        let address = settings.account_extra.business_address.trim().to_owned();
        let location_title = if address.is_empty() {
            crate::i18n::tr_owned("own.web.not_set_55a04b58")
        } else {
            address
        };
        if nav_card(ui, Icon::Globe, &location_title, "BusinessLocationInfo") {
            if premium_locked(premium) {
                crate::ui::components::toast::warning(premium_required_toast());
            } else {
                settings.account_extra.location_panel_open = true;
            }
        }
        section_end(ui);

        // ── I. 聊天机器人 ──────────────────────────────────────
        // openChatbotPopup() 没有会员门禁（:725-739），标题也没有锁图标 —— 这里不加。
        section_header(ui, "PremiumBusinessChatbots2", false);
        let bot = settings
            .account_extra
            .chatbot_username
            .trim()
            .trim_start_matches('@')
            .to_owned();
        let bot_title = if bot.is_empty() {
            crate::i18n::tr_owned("own.web.not_set_55a04b58")
        } else {
            format!("@{}", bot)
        };
        if nav_card(ui, Icon::Bot, &bot_title, "EditProfileChatAutomationInfo") {
            settings.account_extra.chatbot_panel_open = true;
        }
    });

    // ── 弹窗（AvatarEditorDialog / ChangePhoneDialog / UsernameDialog /
    //    PersonalChatDialog / BusinessHoursDialog / BusinessLocationDialog /
    //    BusinessChatbotDialog，统一走 ModalDialog 壳）────────────────
    if settings.account_extra.avatar_editor_open {
        let full_name = {
            let draft = settings.account_extra.draft.clone().unwrap_or_default();
            full_name_of(&draft)
        };
        let accent = settings.account_extra.avatar_accent as u8;
        let out = kit::modal_dialog(
            ui.ctx(),
            "edit_avatar",
            "AccDescrProfilePicture",
            448.0,
            |ui| {
                ui.with_layout(Layout::top_down(Align::Center), |ui| {
                    let (rect, _) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), 128.0),
                        Sense::hover(),
                    );
                    // 有真实头像就画照片（底色只对无头像时的首字母生效）。
                    avatars::paint(
                        ui,
                        Rect::from_center_size(rect.center(), Vec2::splat(120.0)),
                        &full_name,
                        accent,
                        photo,
                        100,
                        false,
                        Priority::High,
                    );
                    ui.add_space(12.0);
                    let (label, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::hover());
                    widgets::text(ui, label.min, "own.settings-account.vatar_color_7d457246", 12.0, theme::text_muted());
                    if accent_swatches(ui, &mut settings.account_extra.avatar_accent) {
                        // 用户显式选过颜色后，不再被 TDLib 强调色覆盖。
                        settings.account_extra.avatar_accent_customized = true;
                        changed = true;
                    }
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        if kit::button(ui, "own.web.upload_a977650d", true) {
                            if let crate::filedlg::PickFile::Picked(path) =
                                crate::filedlg::FileDialog::new(
                                    crate::filedlg::PickPurpose::ProfilePhoto,
                                )
                                .add_filter("AttachPhoto", &["png", "jpg", "jpeg", "webp"])
                                .pick_file()
                            {
                                out.commands.push(SettingsCommand::SetProfilePhoto(path));
                                settings.account_extra.avatar_editor_open = false;
                            }
                        }
                        if kit::button(ui, &crate::i18n::tr("Remove", "RemoveWallpaperAction"), false) {
                            if let Some(current) = photo {
                                if current.id != 0 {
                                    out.commands
                                        .push(SettingsCommand::DeleteProfilePhoto(current.id));
                                    settings.account_extra.avatar_editor_open = false;
                                } else {
                                    note = Some("own.settings-account.urrent_avatar_has_no_removable_pho_dd8fee6d".to_owned());
                                }
                            } else {
                                note = Some("own.settings-account.here_s_no_avatar_to_remove_75581b64".to_owned());
                            }
                        }
                    });
                });
            },
            None::<fn(&mut Ui) -> kit::ModalChoice>,
        );
        if out.closed || out.primary {
            settings.account_extra.avatar_editor_open = false;
        }
    }

    if settings.account_extra.phone_open {
        let closed = info_modal(
            ui,
            "edit_phone",
            &crate::i18n::tr("PhoneNumber", "ActionBotDocumentPhone"),
            "assets/animations/ChangeNumber.tgs",
            Icon::Phone,
            "own.settings-account.ou_can_only_change_your_phone_numb_568b04c3",
        );
        if closed {
            settings.account_extra.phone_open = false;
        }
    }

    if settings.account_extra.username_panel_open {
        let out = kit::modal_dialog(
            ui.ctx(),
            "edit_username",
            &crate::i18n::tr("Username", "UseProxyUsername"),
            512.0,
            |ui| {
                username_manager(
                    ui,
                    &mut settings.account_extra,
                    &mut changed,
                    &mut note,
                    &mut out.commands,
                )
            },
            None::<fn(&mut Ui) -> kit::ModalChoice>,
        );
        if out.closed {
            settings.account_extra.username_panel_open = false;
        }
    }

    if settings.account_extra.channel_panel_open {
        let mut picker_closed = false;
        let out = kit::modal_dialog(
            ui.ctx(),
            "edit_personal_chat",
            // Title = Strings.EditProfileChannelSelect
            &crate::i18n::tr("EditProfileChannelSelect", "EditProfileChannelSelect"),
            448.0,
            |ui| {
                personal_chat_picker(
                    ui,
                    &mut settings.account_extra,
                    &mut changed,
                    &mut out.commands,
                    &mut picker_closed,
                );
            },
            None::<fn(&mut Ui) -> kit::ModalChoice>,
        );
        if out.closed || out.primary || picker_closed {
            settings.account_extra.channel_panel_open = false;
        }
    }

    if settings.account_extra.hours_panel_open {
        let modal = kit::modal_dialog(
            ui.ctx(),
            "edit_business_hours",
            "BusinessHours",
            512.0,
            |ui| {
                let extra = &mut settings.account_extra;
                if kit::switch_row(ui, "BusinessHoursShow", None, &mut extra.hours_enabled) {
                    changed = true;
                }
                kit::divider(ui);
                if kit::text_row(
                    ui,
                    "BusinessHoursTimezone",
                    "Asia/Shanghai",
                    &mut extra.hours_timezone,
                ) {
                    changed = true;
                }
                for day in 0..7 {
                    kit::divider(ui);
                    business_day_row(ui, &week_day(day), day, extra, &mut changed);
                }
            },
            Some(|ui: &mut Ui| -> kit::ModalChoice {
                if kit::button(ui, &crate::i18n::tr("Save", "Save"), true) {
                    kit::ModalChoice::Primary
                } else if kit::button(ui, &crate::i18n::tr("Cancel", "Cancel"), false) {
                    kit::ModalChoice::Close
                } else {
                    kit::ModalChoice::None
                }
            }),
        );
        if modal.primary {
            match business_hours_intervals(&settings.account_extra) {
                Ok(intervals) => {
                    out.commands.push(SettingsCommand::SetBusinessHours {
                        enabled: settings.account_extra.hours_enabled,
                        time_zone_id: business_time_zone_id(&settings.account_extra),
                        intervals,
                    });
                    changed = true;
                    settings.account_extra.hours_panel_open = false;
                }
                Err(message) => {
                    note = Some(message);
                    settings.account_extra.hours_panel_open = true;
                }
            }
        } else if modal.closed {
            settings.account_extra.hours_panel_open = false;
        }
    }

    if settings.account_extra.location_panel_open {
        let modal = kit::modal_dialog(
            ui.ctx(),
            "edit_business_location",
            "ChatLocation",
            448.0,
            |ui| {
                if kit::text_row(
                    ui,
                    "BusinessLocation",
                    crate::i18n::tr_owned("BusinessLocationAddress").as_str(),
                    &mut settings.account_extra.business_address,
                ) {
                    changed = true;
                }
            },
            Some(|ui: &mut Ui| -> kit::ModalChoice {
                if kit::button(ui, &crate::i18n::tr("Save", "Save"), true) {
                    kit::ModalChoice::Primary
                } else if kit::button(ui, &crate::i18n::tr("Cancel", "Cancel"), false) {
                    kit::ModalChoice::Close
                } else {
                    kit::ModalChoice::None
                }
            }),
        );
        if modal.primary {
            let address = settings.account_extra.business_address.trim().to_owned();
            if address.chars().count() > 96 {
                note = Some(crate::i18n::tr_owned(
                    "own.legacy.the_business_address_cannot_exceed_3786608f",
                ));
                settings.account_extra.location_panel_open = true;
            } else {
                settings.account_extra.business_address = address.clone();
                out.commands
                    .push(SettingsCommand::SetBusinessLocation { address });
                changed = true;
                settings.account_extra.location_panel_open = false;
            }
        } else if modal.closed {
            settings.account_extra.location_panel_open = false;
        }
    }

    if settings.account_extra.chatbot_panel_open {
        let modal = kit::modal_dialog(
            ui.ctx(),
            "edit_business_chatbot",
            "PremiumBusinessChatbots2",
            448.0,
            |ui| {
                if kit::text_row(
                    ui,
                    "own.settings-account.ot_username_ace97f67",
                    crate::i18n::tr_owned("BusinessBotLink").as_str(),
                    &mut settings.account_extra.chatbot_username,
                ) {
                    changed = true;
                }
            },
            Some(|ui: &mut Ui| -> kit::ModalChoice {
                if kit::button(ui, &crate::i18n::tr("Save", "Save"), true) {
                    kit::ModalChoice::Primary
                } else if kit::button(ui, &crate::i18n::tr("Cancel", "Cancel"), false) {
                    kit::ModalChoice::Close
                } else {
                    kit::ModalChoice::None
                }
            }),
        );
        if modal.primary {
            let username = settings
                .account_extra
                .chatbot_username
                .trim()
                .trim_start_matches('@')
                .to_owned();
            settings.account_extra.chatbot_username = username.clone();
            out.commands
                .push(SettingsCommand::SetBusinessChatbot { username });
            changed = true;
            settings.account_extra.chatbot_panel_open = false;
        } else if modal.closed {
            settings.account_extra.chatbot_panel_open = false;
        }
    }

    if save {
        let name = settings
            .account_extra
            .draft
            .as_ref()
            .map(|draft| draft.first_name.trim().to_owned())
            .unwrap_or_default();
        if name.is_empty() {
            note = Some(crate::i18n::tr_owned(
                "own.web.first_name_cannot_be_empty_46f3776c",
            ));
        } else if let Some(draft) = settings.account_extra.draft.clone() {
            settings.profile.first_name = draft.first_name.trim().to_owned();
            settings.profile.last_name = draft.last_name.trim().to_owned();
            settings.profile.username = draft.username.trim().trim_start_matches('@').to_owned();
            settings.profile.bio = draft.bio.clone();
            // 保存后重新以服务端资料为基准（保存成功再跑一次 initEditors）：
            // 阶段回到「等回填」，act:name / act:bio 的回包会重建草稿。
            settings.account_extra.draft_phase = DraftPhase::Placeholder;
            changed = true;
            out.commands.push(SettingsCommand::SaveProfile {
                first: settings.profile.first_name.clone(),
                last: settings.profile.last_name.clone(),
                username: settings.profile.username.clone(),
                bio: settings.profile.bio.clone(),
            });
        }
    }

    out.changed = changed;
    out.note = note;
    out
}

/// 用户名弹窗内容（UsernameDialog：主用户名输入 + 保存 + 多用户名可移动/停用）。
fn username_manager(
    ui: &mut Ui,
    extra: &mut AccountExtra,
    changed: &mut bool,
    note: &mut Option<String>,
    commands: &mut Vec<SettingsCommand>,
) {
    // 主用户名固定画在最上面、不可移动：下方列表和计数都必须排除它。
    // 服务端投影已经过滤过一遍，这里再兜底旧状态 / 草稿变化带来的重复。
    let primary = extra
        .draft
        .as_ref()
        .map(|draft| draft.username.trim().trim_start_matches('@').to_owned())
        .unwrap_or_default();
    if !primary.is_empty() {
        extra.extra_usernames.retain(|name| name != &primary);
        extra.disabled_usernames.retain(|name| name != &primary);
    }

    // 主用户名：输入框 + 保存。
    {
        let draft = draft_mut(extra);
        if kit::text_row(
            ui,
            &crate::i18n::tr("Username", "UseProxyUsername"),
            crate::i18n::tr_owned("UsernamePlaceholder").as_str(),
            &mut draft.username,
        ) {
            // 改过用户名也算用户的编辑内容：资料回包不再覆盖草稿（见 AccountExtra::hydrate_draft）。
            extra.mark_draft_dirty();
            *changed = true;
        }
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(16.0);
        if kit::small_button(ui, &crate::i18n::tr("Save", "Save"), true) {
            if let Some(draft) = extra.draft.as_mut() {
                draft.username = draft.username.trim().trim_start_matches('@').to_owned();
            }
            if let Some(username) = extra
                .draft
                .as_ref()
                .map(|draft| draft.username.trim().trim_start_matches('@').to_owned())
            {
                commands.push(SettingsCommand::SetUsername(username));
            }
            *changed = true;
        }
    });
    kit::divider(ui);

    // 主用户名（不可移动）。
    if !primary.is_empty() {
        widgets::settings_row(
            ui,
            Some(Icon::AtSign),
            None,
            &primary,
            Some(crate::i18n::tr_owned("own.settings-account.rimary_username_57c5b321").as_str()),
            false,
            false,
            0.0,
            |_| {},
        );
        kit::divider(ui);
    }

    // 附加用户名：上移 / 下移 / 停用。
    let mut move_from: Option<(usize, bool)> = None;
    let mut disable_at: Option<usize> = None;
    let count = extra.extra_usernames.len();
    for i in 0..count {
        let name = extra.extra_usernames[i].clone();
        let mut up = false;
        let mut down = false;
        let mut off = false;
        widgets::settings_row(
            ui,
            Some(Icon::AtSign),
            None,
            &name,
            Some(crate::i18n::tr_owned("own.settings-account.ctive_usernames_57aace02").as_str()),
            false,
            false,
            176.0,
            |ui| {
                up = kit::small_button(ui, "LinkAbove", false);
                down = kit::small_button(ui, "LinkBelow", false);
                off = kit::small_button(ui, "Disable", false);
            },
        );
        if up && i > 0 {
            move_from = Some((i, true));
        }
        if down && i + 1 < count {
            move_from = Some((i, false));
        }
        if off {
            disable_at = Some(i);
        }
        kit::divider(ui);
    }
    if let Some((from, up)) = move_from {
        let to = if up { from - 1 } else { from + 1 };
        extra.extra_usernames.swap(from, to);
        let mut usernames = extra.extra_usernames.clone();
        if !primary.is_empty() && !usernames.iter().any(|name| name == &primary) {
            usernames.insert(0, primary.clone());
        }
        commands.push(SettingsCommand::ReorderUsernames(usernames));
        *changed = true;
    }
    if let Some(index) = disable_at {
        let name = extra.extra_usernames.remove(index);
        extra.disabled_usernames.push(name.clone());
        commands.push(SettingsCommand::ToggleUsername {
            username: name,
            active: false,
        });
        *changed = true;
    }

    // 已停用用户名：启用。
    let mut enable_at: Option<usize> = None;
    for i in 0..extra.disabled_usernames.len() {
        let name = extra.disabled_usernames[i].clone();
        let mut on = false;
        widgets::settings_row(
            ui,
            Some(Icon::AtSign),
            None,
            &name,
            Some(crate::i18n::tr_owned("own.settings-account.isabled_usernames_a57a9e8d").as_str()),
            false,
            false,
            56.0,
            |ui| {
                on = kit::small_button(ui, "ConnectingToProxyEnable", false);
            },
        );
        if on {
            enable_at = Some(i);
        }
        kit::divider(ui);
    }
    if let Some(index) = enable_at {
        let name = extra.disabled_usernames.remove(index);
        extra.extra_usernames.push(name.clone());
        commands.push(SettingsCommand::ToggleUsername {
            username: name,
            active: true,
        });
        *changed = true;
    }

    // 添加用户名。
    kit::text_row(
        ui,
        "own.legacy.add_a_username_6542be6f",
        crate::i18n::tr_owned("own.settings-account.nter_a_new_username_59a8b8b3").as_str(),
        &mut extra.username_new,
    );
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(16.0);
        if kit::small_button(ui, &crate::i18n::tr("Add", "TodoAddTasksButton"), true) {
            let new_name = extra.username_new.trim().trim_start_matches('@').to_owned();
            if new_name.is_empty() {
                *note = Some(crate::i18n::tr_owned(
                    "own.legacy.enter_a_username_first_31827c9b",
                ));
            } else if new_name == primary
                || extra.extra_usernames.iter().any(|u| *u == new_name)
                || extra.disabled_usernames.iter().any(|u| *u == new_name)
            {
                *note = Some(crate::i18n::tr_owned(
                    "own.legacy.that_username_already_exists_82ede223",
                ));
            } else {
                commands.push(SettingsCommand::SetUsername(new_name.clone()));
                extra.extra_usernames.push(new_name);
                extra.username_new.clear();
                *changed = true;
            }
        }
    });
    ui.add_space(6.0);
}

// ── 语言─────────────────────────

/// 搜索框，返回内容是否变化。
fn search_box(ui: &mut Ui, query: &mut String, placeholder: &str) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::hover());
    ui.painter().rect_stroke(
        rect,
        12.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    icons::paint(
        ui,
        Icon::Search,
        Rect::from_center_size(
            Pos2::new(rect.left() + 20.0, rect.center().y),
            Vec2::splat(16.0),
        ),
        theme::text_muted(),
    );
    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + 36.0, rect.top() + 8.0),
        Pos2::new(rect.right() - 12.0, rect.bottom() - 8.0),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    child
        .add(
            egui::TextEdit::singleline(query)
                .frame(egui::Frame::NONE)
                .margin(Margin::same(0))
                .hint_text(placeholder)
                .font(FontId::proportional(14.0))
                .desired_width(inner.width()),
        )
        .changed()
}

/// 语言列表行，返回是否点击。
/// `pending` = 正在下载该语言包：副标题显示「下载中」，右侧转圈，点击不再重复触发。
fn language_row_dyn(
    ui: &mut Ui,
    pack: &LangPackInfo,
    cached: bool,
    selected: bool,
    pending: bool,
) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 62.0), Sense::click());
    let (fill, border) = if selected {
        (theme::selected_bg(), theme::brand())
    } else if resp.hovered() {
        (theme::list_hover(), theme::pane_divider())
    } else {
        (theme::card_bg(), theme::pane_divider())
    };
    ui.painter().rect_filled(rect, 12.0, fill);
    ui.painter()
        .rect_stroke(rect, 12.0, Stroke::new(1.0, border), StrokeKind::Inside);

    let circle = Rect::from_center_size(
        Pos2::new(rect.left() + 16.0 + 18.0, rect.center().y),
        Vec2::splat(36.0),
    );
    let (circle_bg, circle_fg) = if pack.is_official {
        (theme::brand_soft(), theme::brand())
    } else {
        (theme::segmented_track(), theme::text_muted())
    };
    ui.painter().circle_filled(circle.center(), 18.0, circle_bg);
    icons::paint(ui, Icon::Globe, circle.shrink(10.0), circle_fg);

    let x = circle.right() + 12.0;
    widgets::text(
        ui,
        Pos2::new(x, rect.center().y - 20.0),
        pack.display_name(),
        14.0,
        theme::text_primary(),
    );
    let mut subtitle = String::new();
    if pack.name != pack.display_name() && !pack.name.is_empty() {
        subtitle.push_str(&pack.name);
        subtitle.push_str(" · ");
    }
    subtitle.push_str(&pack.id);
    if pack.total_string_count > 0 && pack.percent() < 100 {
        subtitle.push_str(&format!(" · {}%", pack.percent()));
    }
    if pack.is_beta {
        subtitle.push_str(" · beta");
    }
    if pending {
        subtitle.push_str(" · ");
        subtitle.push_str(&crate::i18n::tr_owned(
            "Downloading",
        ));
    } else if cached {
        subtitle.push_str(" · ");
        subtitle.push_str(&crate::i18n::tr_owned("own.web.cached_d59b2c34"));
    }
    widgets::text(
        ui,
        Pos2::new(x, rect.center().y + 1.0),
        &subtitle,
        12.0,
        theme::text_muted(),
    );
    if pending {
        // 下载中：右侧转圈（全局 ring2 不定态；语言页自己撑住动画重绘）
        ui.ctx().request_repaint();
        widgets::spinner_at(
            ui,
            Rect::from_center_size(
                Pos2::new(rect.right() - 16.0 - 8.0, rect.center().y),
                Vec2::splat(16.0),
            ),
        );
    } else if selected {
        icons::paint(
            ui,
            Icon::Check,
            Rect::from_center_size(
                Pos2::new(rect.right() - 16.0 - 8.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            theme::brand(),
        );
    } else if !cached {
        icons::paint(
            ui,
            Icon::Download,
            Rect::from_center_size(
                Pos2::new(rect.right() - 16.0 - 8.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            theme::text_faint(),
        );
    }
    resp.clicked() && !pending
}

pub fn language_page(
    ui: &mut Ui,
    settings: &mut Settings,
    packs: &[LangPackInfo],
    i18n: &I18n,
    pending: Option<&str>,
) -> PageOutcome {
    let mut out = PageOutcome::default();
    let mut changed = false;
    let mut refresh = false;

    // 页头标题来自 语言包 key Language
    // 没有语言包时用自有文案。
    let title = i18n.tr("Language", "Language");
    out.back = kit::page_header(ui, title, |right| {
        refresh = header_text_button(right, Some(Icon::RotateCcw), "own.web.refresh_38108eaa");
    });

    page_body(ui, "language", |ui| {
        // 说明文案直接用 key（language.desc），切换语言时跟着变。
        let desc = crate::i18n::tr_owned("own.web.language_desc_03fe560d");
        paragraph(ui, &desc, 12.0, theme::text_muted());
        ui.add_space(16.0);
        search_box(
            ui,
            &mut settings.account_extra.lang_query,
            i18n.tr("Search", "Search"),
        );
        ui.add_space(16.0);

        let query = settings.account_extra.lang_query.trim().to_lowercase();
        let current_pack = settings.language.effective_pack_id();
        let mut shown = 0usize;
        let mut apply: Option<LangPackInfo> = None;

        for pack in packs {
            if !query.is_empty() {
                let haystack =
                    format!("{} {} {}", pack.display_name(), pack.name, pack.id).to_lowercase();
                if !haystack.contains(query.as_str()) {
                    continue;
                }
            }
            if shown > 0 {
                ui.add_space(8.0);
            }
            shown += 1;
            let is_pending = pending == Some(pack.id.as_str());
            if language_row_dyn(
                ui,
                pack,
                pack.is_installed,
                current_pack == pack.id,
                is_pending,
            ) {
                apply = Some(pack.clone());
            }
        }
        if shown == 0 {
            empty_state(ui, "own.web.no_language_packs_available_85118c3e");
        }

        if let Some(pack) = apply {
            let pack_id = pack.id.clone();
            let native_name = pack.display_name().to_owned();
            if settings.language.effective_pack_id() != pack_id {
                if let Some(index) = (0..crate::settings::LANGUAGES.len())
                    .find(|index| crate::settings::pack_id_for_index(*index) == pack_id)
                {
                    settings.language.index = index;
                }
                settings.language.pack_id = pack_id.clone();
                settings.language.native_name = native_name.clone();
                changed = true;
                out.language = Some(LanguageAction::Apply {
                    pack_id,
                    native_name,
                });
            }
        }

        if refresh {
            out.language = Some(LanguageAction::Refresh);
        }
    });

    out.changed = changed;
    out
}
