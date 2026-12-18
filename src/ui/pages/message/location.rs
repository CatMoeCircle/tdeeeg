//! 位置 / 实时位置 / 地点（messageLocation / LiveLocation / Venue）。
//!
//! 地图走真实 TDLib 缩略图：
//!
//! - 尺寸 320×200，可用宽度不足时等比收缩；三个内容变体尺寸完全一致；
//! - 底图是 `getMapThumbnailFile` 的 PNG 缩略图，下载中只有
//!   占位底色，没有进度圈 / 角标；
//! - 居中的装饰性定位针：普通位置是白色圆点；实时位置嵌发送者头像；
//!   地点是白色圆点（有类型时走 FOURSQUARE 图标 —— 本项目不拉外网 CDN，统一用圆点）；
//! - 点击打开 Google Maps；实时位置也一样
//!   `OpenLiveLocation` 在消息侧是被注释掉的。
//!
//! 地图的请求 / 缓存 / 绘制统一在 [`super::map_view`]，本模块只管三段各自的排版：
//! - 普通位置：只有地图；
//! - 实时位置：地图 + 绿点 + 「实时位置 · 剩余 xx 分钟 / 小时 / 已结束」；
//! - 地点（Venue）：地图 + 红色 MapPin + 14pt 中粗标题 + 12pt 灰字地址（缩进 24pt）。
//!
//! 契约见 ui/message/mod.rs 模块文档：命中本部件负责的类型时绘制并返回 true，
//! 否则不绘制任何东西、返回 false。

use std::f32::consts::TAU;
use std::time::{SystemTime, UNIX_EPOCH};

use eframe::egui::{Align, Color32, FontId, Layout, Pos2, Rect, Sense, Ui, UiBuilder, Vec2};

use crate::store::message::{LocationKind, LocationMsg, MessageContent, MessageView};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::pages::message::map_view::{self, PinKind};

/// 位置气泡的**最小**宽度：地图铺满可用列，但地图在很窄的容器里不能小到看不出来。
///
/// 地图铺满可用列，没有 320 的宽度上限：锁 320 会在更宽的气泡里留出大片空白。
const MAP_MIN_W: f32 = 320.0;
/// 地图默认宽高比 8:5（只在测试里用）。
#[cfg(test)]
const MAP_W: f32 = 320.0;
#[cfg(test)]
const MAP_H: f32 = 200.0;
/// 实时位置绿点标签行高。
const LIVE_ROW_H: f32 = 18.0;
/// 地点标题前的 MapPin 颜色：它标识的是「地点」而不是「定位」。
const MAP_PIN: Color32 = Color32::from_rgb(0xef, 0x44, 0x44);

pub fn draw(ui: &mut Ui, msg: &MessageView) -> bool {
    let MessageContent::Location(loc) = &msg.content else {
        return false;
    };
    let _ = ui.scope_builder(
        UiBuilder::new().layout(Layout::top_down(Align::Min)),
        |ui| {
            // 关闭默认 item_spacing，间距全部用固定 pt。
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            // 地图铺满可用宽度（和富文本地图块一致）；只保证一个最小宽度，
            // 免得极窄容器把地图压成一条线。
            let width = ui.available_width().max(MAP_MIN_W);
            ui.set_width(width);
            if loc.kind == LocationKind::Venue {
                venue_body(ui, loc, msg, width);
            } else {
                map_body(ui, loc, msg, width);
            }
        },
    );
    true
}

/// 位置 / 实时位置：地图块；实时位置下面补一行「绿点 + 剩余时间」。
fn map_body(ui: &mut Ui, loc: &LocationMsg, msg: &MessageView, width: f32) {
    // 实时位置的头像针要跟着发送者走；没有头像时退回白点针（不画空圆环）。
    let fallback = crate::store::models::AvatarPhoto::default();
    let avatar = msg.sender_photo.as_ref().unwrap_or(&fallback);
    let pin = if loc.kind == LocationKind::LiveLocation {
        PinKind::Avatar(avatar)
    } else {
        PinKind::Dot
    };
    // 三个变体的地图都是 320×200（实际），`extent` 会按可用宽度再收一档。
    let shown = map_view::show(map_view::MapSpec {
        ui,
        width,
        latitude: loc.latitude,
        longitude: loc.longitude,
        zoom: 16,
        src_width: 0,
        src_height: 0,
        pin,
        id_salt: ("location", msg.id, 0u8),
    });
    debug_assert!(shown.rect.width() <= width + 0.5);
    if shown.response.clicked() {
        map_view::open_in_maps(ui.ctx(), loc.latitude, loc.longitude);
    }
    if loc.kind == LocationKind::LiveLocation {
        ui.add_space(4.0);
        live_row(ui, loc, msg, width);
    }
}

/// 地点（Venue）：地图 + 红色 pin 标题 + 灰字地址（缩进 24pt）。
fn venue_body(ui: &mut Ui, loc: &LocationMsg, msg: &MessageView, width: f32) {
    let shown = map_view::show(map_view::MapSpec {
        ui,
        width,
        latitude: loc.latitude,
        longitude: loc.longitude,
        zoom: 16,
        src_width: 0,
        src_height: 0,
        pin: PinKind::Dot,
        id_salt: ("venue", msg.id, 0u8),
    });
    if shown.response.clicked() {
        map_view::open_in_maps(ui.ctx(), loc.latitude, loc.longitude);
    }
    ui.add_space(6.0);

    let title = if loc.title.trim().is_empty() {
        "未命名地点"
    } else {
        loc.title.trim()
    };
    let title_color = theme::text_primary();
    let title_w = (width - 24.0).max(40.0);
    let galley = ui.painter().layout(
        title.to_owned(),
        FontId::proportional(14.0),
        title_color,
        title_w,
    );
    let row_h = galley.size().y.max(16.0);
    let (row, _) = ui.allocate_exact_size(Vec2::new(width, row_h), Sense::hover());
    let pin_rect = Rect::from_center_size(
        Pos2::new(row.left() + 8.0, row.center().y),
        Vec2::splat(16.0),
    );
    icons::paint(ui, Icon::MapPin, pin_rect, MAP_PIN);
    let pos = Pos2::new(row.left() + 24.0, row.center().y - galley.size().y * 0.5);
    // egui 没有字重：0.3pt 偏移重绘一次模拟半粗。
    let painter = ui.painter();
    painter.galley(pos + Vec2::new(0.3, 0.0), galley.clone(), title_color);
    painter.galley(pos, galley, title_color);

    // 外层纵向排布，间距 4pt。
    ui.add_space(4.0);
    let address = if loc.address.trim().is_empty() {
        "地址未知"
    } else {
        loc.address.trim()
    };
    paragraph(ui, 24.0, width, address, 12.0, theme::text_muted());
}

/// 实时位置下一行：绿色小圆点 + 剩余时间。
fn live_row(ui: &mut Ui, loc: &LocationMsg, msg: &MessageView, width: f32) {
    let text = live_text(loc, msg);
    let (row, _) = ui.allocate_exact_size(Vec2::new(width, LIVE_ROW_H), Sense::hover());
    let painter = ui.painter();
    let dot = Pos2::new(row.left() + 4.0, row.center().y);
    // 呼吸外圈：纯视觉，不涉及真实定位（只有静态绿点，这里补一点「实时」的动感）。
    let time = ui.input(|input| input.time) as f32;
    let pulse = 0.5 + 0.5 * (TAU * time / 2.4).sin();
    painter.circle_filled(
        dot,
        4.0 + pulse * 1.4,
        theme::ONLINE_GREEN.gamma_multiply(0.18 + 0.18 * (1.0 - pulse)),
    );
    painter.circle_filled(dot, 3.5, theme::ONLINE_GREEN);
    let color = theme::text_muted();
    let galley = painter.layout_no_wrap(text, FontId::proportional(12.0), color);
    painter.with_clip_rect(row).galley(
        Pos2::new(row.left() + 14.0, row.center().y - galley.size().y * 0.5),
        galley,
        color,
    );
}

/// 实时位置剩余时间：TDLib live_period 是相对消息发送时间（msg.date）的秒数。
fn live_text(loc: &LocationMsg, msg: &MessageView) -> String {
    if loc.live_period <= 0 {
        // live_period 缺失（未开始 / 已清理）时按「共享中」处理，而不是显示负数剩余时间。
        return "实时位置 · 共享中".to_owned();
    }
    let now = now_seconds();
    let sent = if msg.date > 0 { msg.date } else { now };
    let remaining = (sent + loc.live_period as i64 - now).max(0);
    if remaining <= 0 {
        // 文文案 locationShare.liveEnded
        return "实时位置已结束".to_owned();
    }
    let minutes = ((remaining + 59) / 60).max(1);
    if minutes >= 60 {
        format!("实时位置 · 剩余 {} 小时", minutes / 60)
    } else {
        format!("实时位置 · 剩余 {minutes} 分钟")
    }
}

fn now_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

/// 画一段自动换行文字（返回占用高度）；x_off 用于 24pt 缩进。
fn paragraph(ui: &mut Ui, x_off: f32, width: f32, text: &str, size: f32, color: Color32) -> f32 {
    let text = text.trim_end();
    if text.is_empty() {
        return 0.0;
    }
    let wrap = (width - x_off).max(24.0);
    let galley = ui
        .painter()
        .layout(text.to_owned(), FontId::proportional(size), color, wrap);
    let height = galley.size().y;
    let (row, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    ui.painter()
        .galley(Pos2::new(row.left() + x_off, row.top()), galley, color);
    height
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::message::{LocationKind, LocationMsg, MessageView};

    fn location(kind: LocationKind) -> LocationMsg {
        LocationMsg {
            kind,
            title: "某地".to_owned(),
            address: "某条路 1 号".to_owned(),
            latitude: 26.346691,
            longitude: -81.45378,
            live_period: 0,
        }
    }

    #[test]
    fn live_text_handles_expired_and_ongoing() {
        let msg = MessageView {
            id: 7,
            date: now_seconds() - 120,
            ..MessageView::default()
        };
        let mut loc = location(LocationKind::LiveLocation);
        loc.live_period = 3600;
        let text = live_text(&loc, &msg);
        assert!(text.starts_with("实时位置 · 剩余"), "实际 {text}");

        // 已经超过 live_period：显示「已结束」而不是负数。
        loc.live_period = 60;
        assert_eq!(live_text(&loc, &msg), "实时位置已结束");

        // live_period 缺失：按共享中处理。
        loc.live_period = 0;
        assert_eq!(live_text(&loc, &msg), "实时位置 · 共享中");
    }

    #[test]
    fn venue_and_location_share_the_same_map_box() {
        // 三个变体的地图尺寸一致，不应再有 venue 更矮的旧口径。
        // 地图**铺满**可用宽度（不再锁 320pt），高度按 8:5 换算。
        let wide = map_view::extent(0, 0, 460.0);
        assert_eq!(wide.x, 460.0, "铺满可用宽度，不留白边");
        assert!((wide.x / wide.y - 460.0 / 287.5).abs() < 0.02);

        let narrow = map_view::extent(0, 0, 200.0);
        assert_eq!(narrow.x, 200.0);
        assert!((narrow.x / narrow.y - MAP_W / MAP_H).abs() < 0.02);
    }

    #[test]
    fn location_variants_are_distinguished() {
        assert_ne!(LocationKind::Location, LocationKind::Venue);
        assert_ne!(LocationKind::Location, LocationKind::LiveLocation);
        let loc = location(LocationKind::Venue);
        assert_eq!(loc.title, "某地");
    }

    /// 无头冒烟：三种位置内容都排得完一帧、不 panic，且地图铺满可用宽度。
    #[test]
    fn all_location_variants_draw_without_panic() {
        use eframe::egui;

        let mut message = MessageView::default();
        message.id = 11;
        for kind in [
            LocationKind::Location,
            LocationKind::LiveLocation,
            LocationKind::Venue,
        ] {
            message.content = MessageContent::Location(location(kind));
            let context = egui::Context::default();
            let mut raw = egui::RawInput::default();
            raw.screen_rect = Some(egui::Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(500.0, 800.0),
            ));
            // 无头跑一帧：纹理增量没有 back-end 消费，必须显式丢弃（epaint 的 Drop 会 panic）。
            let mut output = context.run_ui(raw, |ui| {
                assert!(draw(ui, &message), "{kind:?} 应由本部件认领");
                let size = ui.min_rect().size();
                // 铺满可用宽度（不再锁 320），但也不能溢出容器。
                assert!(size.x <= 500.0 + 0.5, "{kind:?} 横向溢出容器：{}", size.x);
                assert!(
                    size.x >= MAP_MIN_W - 0.5,
                    "{kind:?} 地图被压得过窄：{}",
                    size.x
                );
            });
            output.textures_delta.clear();
        }
    }
}
