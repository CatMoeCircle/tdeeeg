//! 名片（messageContact）。
//!
//! 280pt 圆角卡片 = accent 多色渐变底（16s 缓慢循环流动）+
//! 左侧 3pt 斜纹彩条 + 44pt 头像 + 名字（accent 主色，16pt）/ 电话（14pt）；
//! 已知用户（user_id > 0）底部再加一条分隔线与「发消息 / 添加联系人」两个品牌色操作
//! （悬停时略降透明度，纯视觉，点击不做事）。未知用户（user_id <= 0）按
//! 只显示头像与名字、没有操作行。
//!
//! 布局注意：出站消息的气泡内容区是 right_to_left 布局，所以卡片内部用
//! allocate_ui_with_layout(固定宽度, 显式 LTR) 明确方向与宽度，避免被父布局撑满气泡。
//!
//! 契约见 ui/message/mod.rs 模块文档：命中本部件负责的类型时绘制并返回 true。

use std::f32::consts::TAU;

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Layout, Pos2, Rect, Sense,
    Shape, Stroke, Ui, Vec2,
};

use crate::store::message::{ContactMsg, MessageContent, MessageView};
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::avatars;

/// 卡片期望宽度 280；可用宽度更小时收缩。
const CARD_W: f32 = 280.0;
/// 卡片圆角 12。
const CARD_RADIUS: f32 = 12.0;
/// 左侧彩条宽度 3。
const STRIPE_W: f32 = 3.0;
/// 卡片左内边距 16。
const PAD_L: f32 = 16.0;
/// 卡片右内边距 12。
const PAD_R: f32 = 12.0;
/// 卡片上下内边距 12。
const PAD_V: f32 = 12.0;
/// 头像直径（48 扣掉卡片内边距后按 44pt 收口）。
const AVATAR: f32 = 44.0;
/// 头像与文字列的间距 12。
const GAP: f32 = 12.0;
/// 操作行高度 40。
const ACTION_H: f32 = 40.0;
/// 操作行分隔线的左右缩进 16。
const ACTION_INSET: f32 = 16.0;
/// 名字字号 16。
const NAME_SIZE: f32 = 16.0;
/// 电话字号 14。
const PHONE_SIZE: f32 = 14.0;
/// 操作按钮字号。
const ACTION_SIZE: f32 = 14.0;
/// 渐变流动周期 16 秒。
const CYCLE_SECS: f32 = 16.0;

pub fn draw(ui: &mut Ui, msg: &MessageView) -> bool {
    let MessageContent::Contact(item) = &msg.content else {
        return false;
    };
    let name = display_name(item);
    let phone = phone_text(item);
    let known = item.user_id > 0;
    let accent = accent_index(item, msg);
    // 气泡内可用宽度可能小于 280（窄窗口 / 小面板），先按可用宽度收口再建子 Ui。
    let width = ui.available_width().min(CARD_W);
    ui.allocate_ui_with_layout(Vec2::new(width, 0.0), Layout::top_down(Align::Min), |ui| {
        // 关闭默认 item_spacing，卡片内间距全部用固定 pt。
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        ui.set_width(width);
        card(
            ui,
            msg,
            &name,
            &phone,
            known,
            accent,
            width,
            item.photo.as_ref(),
            item.deleted,
        );
    });
    true
}

/// 画整张名片卡（背景 + 彩条 + 头像 + 文字 + 操作行）。
fn card(
    ui: &mut Ui,
    msg: &MessageView,
    name: &str,
    phone: &str,
    known: bool,
    accent: u8,
    width: f32,
    photo: Option<&crate::store::models::AvatarPhoto>,
    deleted: bool,
) {
    let show_phone = known && !phone.is_empty();
    let header_h = PAD_V * 2.0 + AVATAR;
    let actions_h = if known { 1.0 + ACTION_H } else { 0.0 };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, header_h + actions_h), Sense::hover());
    if rect.width() < 40.0 || rect.height() < 20.0 {
        return;
    }

    paint_card_bg(ui, rect, accent as usize);
    paint_stripe(ui.painter(), rect, accent as usize);

    // 头像：圆角跟「设置 → 外观 → 聊天列表 → 头像圆角角度」保持一致。
    let avatar_rect = Rect::from_min_size(
        Pos2::new(rect.left() + PAD_L, rect.top() + PAD_V),
        Vec2::splat(AVATAR),
    );
    avatars::paint_account(
        ui,
        avatar_rect,
        name,
        accent,
        photo,
        deleted,
        super::avatar_radius(ui),
        false,
        Priority::Low,
    );

    // 名字在左、电话在下面，整块在头像高度里垂直居中。
    let text_left = avatar_rect.right() + GAP;
    let text_w = (rect.right() - PAD_R - text_left).max(16.0);
    let accent_color = accent_text(accent as usize);
    let name_galley = ellipsized(ui, name, FontId::proportional(NAME_SIZE), text_w);
    let phone_galley =
        show_phone.then(|| ellipsized(ui, phone, FontId::proportional(PHONE_SIZE), text_w));
    let name_h = name_galley.size().y;
    let phone_h = phone_galley
        .as_ref()
        .map(|galley| galley.size().y + 1.0)
        .unwrap_or(0.0);
    let mut y = rect.top() + PAD_V + ((AVATAR - (name_h + phone_h)) * 0.5).max(0.0);
    let painter = ui.painter();
    // egui 没有字重：0.3pt 偏移重绘一次模拟半粗。
    painter.galley(
        Pos2::new(text_left + 0.3, y),
        name_galley.clone(),
        accent_color,
    );
    painter.galley(Pos2::new(text_left, y), name_galley, accent_color);
    y += name_h;
    if let Some(galley) = phone_galley {
        painter.galley(Pos2::new(text_left, y + 1.0), galley, theme::text_primary());
    }

    if !known {
        return;
    }

    // 操作行：accent 25% 分隔线 + 两个等宽操作。
    let action_top = rect.top() + header_h;
    let [ar, ag, ab, _] = accent_color.to_srgba_unmultiplied();
    let divider = Rect::from_min_size(
        Pos2::new(rect.left() + ACTION_INSET, action_top),
        Vec2::new((width - ACTION_INSET * 2.0).max(1.0), 1.0),
    );
    ui.painter().rect_filled(
        divider,
        CornerRadius::ZERO,
        Color32::from_rgba_unmultiplied(ar, ag, ab, 64),
    );

    let mid = rect.center().x;
    let button_top = action_top + 1.0;
    let buttons = [
        (
            Rect::from_min_max(
                Pos2::new(rect.left(), button_top),
                Pos2::new(mid, button_top + ACTION_H),
            ),
            crate::i18n::tr("SendMessage", "发送消息"),
        ),
        (
            Rect::from_min_max(
                Pos2::new(mid, button_top),
                Pos2::new(rect.right(), button_top + ACTION_H),
            ),
            crate::i18n::tr("AddContactTitle", "添加联系人"),
        ),
    ];
    for (index, (button, label)) in buttons.into_iter().enumerate() {
        let response = ui.interact(
            button,
            egui::Id::unique(("msg-contact-action", msg.id, index)),
            Sense::click(),
        );
        let response = response.on_hover_cursor(CursorIcon::PointingHand);
        // 悬停时整段文字淡到 80%，点击不做任何事。
        let color = if response.hovered() {
            accent_color.gamma_multiply(0.8)
        } else {
            accent_color
        };
        ui.painter().text(
            button.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(ACTION_SIZE),
            color,
        );
    }
}

/// 卡片底色：多个 accent 色 stop（alpha 0.18）的 120deg 线性渐变，
/// 渐变范围 240%，再以 16s ease-in-out 来回移动。
/// egui 用「逐行梯形网格」实现：每行左右顶点的颜色按渐变轴投影取样，位置随 time 缓慢循环。
fn paint_card_bg(ui: &Ui, rect: Rect, accent: usize) {
    let (c0, c1) = theme::avatar_gradient(accent);
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        CornerRadius::same(CARD_RADIUS as u8),
        theme::card_bg(),
    );

    // 16s ease-in-out 循环（0%/100% 位置 0%，50% 位置 100%）。
    let time = ui.input(|input| input.time) as f32;
    let phase = 0.5 - 0.5 * (TAU * time / CYCLE_SECS).cos();
    // 120deg 线性渐变：方向向量 (sin120, -cos120) = (0.866, 0.5)，屏幕坐标向右下。
    let dir = Vec2::new(0.866_025_4, 0.5);
    let max_proj = rect.width() * dir.x + rect.height() * dir.y;
    if max_proj <= 0.5 {
        return;
    }

    let uv = egui::epaint::WHITE_UV;
    let mut mesh = egui::Mesh::default();
    let row_h = 1.5;
    let rows = ((rect.height() / row_h).ceil() as usize).max(1);
    for index in 0..rows {
        let y0 = rect.top() + index as f32 * row_h;
        let y1 = (y0 + row_h).min(rect.bottom());
        if y1 <= y0 {
            break;
        }
        let inset0 = corner_inset(y0 - rect.top(), rect.height(), CARD_RADIUS);
        let inset1 = corner_inset(y1 - rect.top(), rect.height(), CARD_RADIUS);
        let quad = [
            Pos2::new(rect.left() + inset0, y0),
            Pos2::new(rect.right() - inset0, y0),
            Pos2::new(rect.right() - inset1, y1),
            Pos2::new(rect.left() + inset1, y1),
        ];
        let base = mesh.vertices.len() as u32;
        for pos in quad {
            let u = ((pos.x - rect.left()) * dir.x + (pos.y - rect.top()) * dir.y) / max_proj;
            // background-size 240% → 可见窗口只占渐变图 1/2.4；位移范围 (1 - 1/2.4) = 0.5833。
            let p = u / 2.4 + 0.583_333 * phase;
            mesh.vertices.push(egui::epaint::Vertex {
                pos,
                uv,
                color: tint_at(p, c0, c1),
            });
        }
        mesh.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    painter.add(Shape::mesh(mesh));
}

/// 圆角行内缩：dy 处行跨度要收进 radius 的圆角里（egui 的 Mesh 不能按圆角裁剪）。
fn corner_inset(dy: f32, height: f32, radius: f32) -> f32 {
    let d = dy.min(height - dy).max(0.0);
    if d >= radius {
        return 0.0;
    }
    let dx = radius - d;
    radius - (radius * radius - dx * dx).max(0.0).sqrt()
}

/// 渐变取样：accent 两色闭环（c0 → c1 → c0），alpha 0.18 叠在卡片底色上（stop 透明度）。
fn tint_at(p: f32, c0: Color32, c1: Color32) -> Color32 {
    let p = p.rem_euclid(1.0);
    let mix = if p < 0.5 { p * 2.0 } else { (1.0 - p) * 2.0 };
    let color = theme::blend(c0, c1, mix);
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, 46)
}

/// 左侧斜纹彩条：这里用 4pt 斜平行四边形循环。
fn paint_stripe(painter: &egui::Painter, rect: Rect, accent: usize) {
    let (c0, c1) = theme::avatar_gradient(accent);
    let colors = [c0, c1];
    let top = rect.top() + CARD_RADIUS;
    let bottom = rect.bottom() - CARD_RADIUS;
    if bottom <= top {
        return;
    }
    let seg = 4.0;
    let mut y = top;
    let mut index = 0usize;
    while y < bottom {
        let y1 = (y + seg).min(bottom);
        let offset = STRIPE_W;
        painter.add(Shape::convex_polygon(
            vec![
                Pos2::new(rect.left(), y),
                Pos2::new(rect.left() + STRIPE_W, y - offset),
                Pos2::new(rect.left() + STRIPE_W, y1 - offset),
                Pos2::new(rect.left(), y1),
            ],
            colors[index % colors.len()],
            Stroke::NONE,
        ));
        y = y1;
        index += 1;
    }
}

/// 名字单行截断：超宽时逐字回退并补省略号（egui 没有内置 truncate 的 painter 版本）。
fn ellipsized(ui: &Ui, text: &str, font: FontId, max_w: f32) -> std::sync::Arc<egui::Galley> {
    let color = Color32::PLACEHOLDER;
    let full = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font.clone(), color);
    if full.size().x <= max_w {
        return full;
    }
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let candidate: String = chars.iter().collect::<String>() + "…";
        let galley = ui.painter().layout_no_wrap(candidate, font.clone(), color);
        if galley.size().x <= max_w {
            return galley;
        }
    }
    full
}

/// 名片展示名：优先用消息里携带的姓名。
fn display_name(item: &ContactMsg) -> String {
    let name = item.name.trim();
    if name.is_empty() {
        crate::i18n::tr("Contacts", "联系人")
    } else {
        name.to_owned()
    }
}

/// 电话号码：TDLib 给的不带前导 +，这里补齐（一处理）。
fn phone_text(item: &ContactMsg) -> String {
    let phone = item.phone.trim();
    if phone.is_empty() {
        return String::new();
    }
    format!("+{}", phone.trim_start_matches('+'))
}

/// 联系人色号：用户自己的颜色设置优先；缓存里没有时按 abs(user_id) % 7 稳定取内置色，
/// 未知用户退回发送者色号。
fn accent_index(item: &ContactMsg, msg: &MessageView) -> u8 {
    if item.user_id > 0 {
        item.accent.unwrap_or_else(|| {
            item.user_id
                .rem_euclid(theme::AVATAR_GRADIENTS.len() as i64) as u8
        })
    } else {
        msg.accent
    }
}

/// 名片文字主色：用 TDLib accent color；这里取内置渐变的两端
/// 浅色主题用深色端保证对比度，深色主题用亮色端。
fn accent_text(accent: usize) -> Color32 {
    let (top, bottom) = theme::avatar_gradient(accent);
    if theme::is_dark() {
        top
    } else {
        bottom
    }
}
