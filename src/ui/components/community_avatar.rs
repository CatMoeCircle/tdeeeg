//! 社区头像：三张折叠卡片（最上层是社区真实头像）。
//!
//! - 后两张卡片各自向左错开并轻微倾斜（-rotate-12 / -rotate-6、-translate-x-1.25 / -0.5、
//!   第二张再往下 1px），白 / 灰底 + 1px 边框 + shadow-sm，圆角 24%；
//! - 最上层是圆角 24% 的社区头像（有照片画照片，否则渐变 + 首字母）。
//!
//! 尺寸完全跟着传入的 `rect` 缩放（用 `size-class` 控制 8/10/20/24 四档
//! 这里由调用方给 rect，同一份实现画所有档位）。
//!
//! 另外提供 UI → App 的「打开社区详情」请求桥（与消息部件用 egui 临时数据
//! 传事件的机制一致）：UI 只登记意图，App 在 `community_frame` 里消费，
//! UI 层不直接碰 TDLib / App 状态。

use eframe::egui::{self, Pos2, Rect, Stroke, Vec2};

use crate::store::models::AvatarPhoto;
use crate::tdlib::queue::Priority;
use crate::theme;

/// 前面那张折叠卡的旋转角。
const BACK_ROTATION_FAR: f32 = -12.0;
/// 后面那张折叠卡的旋转角。
const BACK_ROTATION_NEAR: f32 = -6.0;
/// `-translate-x-1.25 translate-y-[1px]`：Tailwind 1.25 = 0.3125rem = 5px。
const BACK_OFFSET_FAR: Vec2 = Vec2::new(-5.0, 1.0);
/// `-translate-x-0.5`：2px。
const BACK_OFFSET_NEAR: Vec2 = Vec2::new(-2.0, 0.0);
/// 圆角百分比。
const AVATAR_RADIUS_PCT: u8 = 24;

/// egui 临时数据 key：UI 请求打开某个社区的详情弹窗（值 = community id）。
const OPEN_REQUEST_ID: &str = "tdeeeg-community-open-request";

/// 画社区头像。`rect` 是正面头像（最上层那张）的矩形，折叠卡按
/// 旋转 / 平移从同一矩形派生。
pub fn community_avatar(
    ui: &mut egui::Ui,
    rect: Rect,
    photo: Option<&AvatarPhoto>,
    title: &str,
    accent: u8,
) {
    if !ui.is_rect_visible(rect) || rect.width() < 2.0 || rect.height() < 2.0 {
        return;
    }
    // 名称还没从缓存里拿到时用「社区」的首字兜底（同义）
    // 空标题在 avatars::paint 里会直接跳过渐变底，折叠卡上会缺一块。
    let fallback = crate::i18n::web("lng_community_title", "社区");
    let title = if title.trim().is_empty() {
        fallback.as_str()
    } else {
        title
    };
    // 折叠卡与正脸同尺寸；圆角 24% 按短边算（egui 的 avatar 语义一致）。
    let radius = rect.width().min(rect.height()) * (AVATAR_RADIUS_PCT as f32 / 100.0);
    // shadow-sm：用主题投影色铺一层 2px 下偏移的暗淡轮廓，不做真正的高斯模糊
    // （单张头像尺寸下与 的 shadow-sm 观感一致，且不需要额外的模糊通道）。
    let shadow = theme::glass_shadow().color;

    let paint_card = |rotation: f32, offset: Vec2, lift: f32| {
        let points = rounded_rect_points(rect, radius, rotation, offset);
        // 投影：同一轮廓再往下偏 2px，先画，卡片盖在上面只露出下缘。
        let shadow_points =
            rounded_rect_points(rect, radius, rotation, offset + Vec2::new(0.0, 2.0));
        ui.painter().add(egui::Shape::convex_polygon(
            shadow_points,
            shadow,
            Stroke::NONE,
        ));
        // 折叠卡底色：比正脸更靠后的那张更暗一点（浅色模式两张都是白
        // 深色模式 gray-600 / gray-700；用主题色向正文色混合同一档，明暗都不刺眼）。
        let fill = theme::blend(theme::card_bg(), theme::text_primary(), lift);
        ui.painter().add(egui::Shape::convex_polygon(
            points,
            fill,
            Stroke::new(1.0, theme::divider()),
        ));
    };
    // 先画最远的那张（-12°、更暗、更靠左），再画近的那张（-6°）。
    paint_card(BACK_ROTATION_FAR, BACK_OFFSET_FAR, 0.18);
    paint_card(BACK_ROTATION_NEAR, BACK_OFFSET_NEAR, 0.10);

    // 最上层：真实社区头像。走统一的头像管线（照片 / 渐变 + 首字母 / 下载调度都在里面）。
    crate::ui::components::avatars::paint(
        ui,
        rect,
        title,
        accent,
        photo,
        AVATAR_RADIUS_PCT,
        false,
        Priority::High,
    );
}

/// 圆角矩形的轮廓点（顺时针），再绕中心旋转 `rotation_deg` 并平移 `offset`。
///
/// egui 没有「旋转的圆角矩形」图元：用 CSS transform 直接转 DOM，这里只能自己
/// 生成点再用 `Shape::convex_polygon` 画。每角 4 段折线，24~96pt 的尺寸下肉眼看不出棱角。
fn rounded_rect_points(rect: Rect, radius: f32, rotation_deg: f32, offset: Vec2) -> Vec<Pos2> {
    let radius = radius.max(0.0).min(rect.width().min(rect.height()) * 0.5);
    let mut points = Vec::with_capacity(4 * 5);
    if radius <= 0.5 {
        points.extend([
            Pos2::new(rect.right(), rect.top()),
            Pos2::new(rect.right(), rect.bottom()),
            Pos2::new(rect.left(), rect.bottom()),
            Pos2::new(rect.left(), rect.top()),
        ]);
    } else {
        // (圆心, 起始角)：右上 -90° → 右下 0° → 左下 90° → 左上 180°，顺时针一圈。
        let corners = [
            (
                Pos2::new(rect.right() - radius, rect.top() + radius),
                -90.0_f32,
            ),
            (
                Pos2::new(rect.right() - radius, rect.bottom() - radius),
                0.0,
            ),
            (
                Pos2::new(rect.left() + radius, rect.bottom() - radius),
                90.0,
            ),
            (Pos2::new(rect.left() + radius, rect.top() + radius), 180.0),
        ];
        for (center, start_deg) in corners {
            for step in 0..=4 {
                let angle = (start_deg + step as f32 * 22.5).to_radians();
                points.push(Pos2::new(
                    center.x + radius * angle.cos(),
                    center.y + radius * angle.sin(),
                ));
            }
        }
    }
    let center = rect.center();
    let rotation = rotation_deg.to_radians();
    let (sin, cos) = rotation.sin_cos();
    points
        .into_iter()
        .map(|point| {
            let delta = point - center;
            Pos2::new(
                center.x + delta.x * cos - delta.y * sin,
                center.y + delta.x * sin + delta.y * cos,
            ) + offset
        })
        .collect()
}

// ── UI → App 请求桥 ─────────────────────────────────────────

/// 请求打开社区详情弹窗（资料页入口卡 / 服务消息卡片点击时调用）。
///
/// 只写 egui 临时数据；同一帧内多次点击后者覆盖前者（只可能有一个弹窗）。
pub fn request_open(ctx: &egui::Context, community_id: i64) {
    if community_id <= 0 {
        return;
    }
    ctx.data_mut(|data| {
        data.insert_temp(egui::Id::unique(OPEN_REQUEST_ID), community_id);
    });
}

/// App 侧取走本帧的打开请求。
pub fn take_open_request(ctx: &egui::Context) -> Option<i64> {
    ctx.data_mut(|data| data.remove_temp::<i64>(egui::Id::unique(OPEN_REQUEST_ID)))
}
