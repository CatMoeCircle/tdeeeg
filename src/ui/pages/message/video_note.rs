//! 圆视频（messageVideoNote）的播放桥：App 的 GStreamer 会话 → 消息里的圆形画面。
//!
//! 分工对齐 `app::stories` 的视频故事：
//! - **App 独占** `MediaSession`：每帧 `pull_frame` 把最新帧上传成纹理，再把「在播 / 位置 /
//!   时长 / 当前帧纹理」写进本模块的临时快照；同一时刻只允许一条圆视频会话
//!   （`App::toggle_note_media`），消息滚出视口就回收；
//! - **消息部件只读快照**：自己画圆形画面与叠层（播放键 / 进度环 / 胶囊），点击只发
//!   `MediaActionEvent::PlayNote`，不直接碰播放器。
//!
//! 为什么不复用 `playback::Snapshot`：那份快照是所有消息共用的「一条会话」全局单例，
//! 语音条 / 音频卡 / 播放器都按 message_id 比对；圆视频还要额外带一帧纹理，单独一份
//! 快照既不会把别人带偏，也不会在暂停时被别人的会话挤掉。

use eframe::egui::{self, Color32, Mesh, Pos2, Rect, TextureHandle, Vec2};

/// App 每帧发布的圆视频播放快照。
#[derive(Clone)]
pub struct Link {
    pub message_id: u64,
    pub playing: bool,
    pub position_ms: i64,
    /// 播放器报的真实时长（毫秒）；0 表示还没拿到元数据，UI 退回 TDLib 的整数秒。
    pub duration_ms: i64,
    /// 最新一帧的贴图（方形源，绘制时按内切圆采样）。
    pub frame: Option<TextureHandle>,
}

impl Link {
    /// 播放进度 0..=1；时长未知时保持 0，不按墙钟伪造。
    pub fn ratio(&self) -> f32 {
        if self.duration_ms <= 0 {
            0.0
        } else {
            (self.position_ms.max(0) as f32 / self.duration_ms as f32).clamp(0.0, 1.0)
        }
    }

    /// 剩余毫秒（左下胶囊显示「还剩多久」，与 的 noteRemaining 一致）。
    pub fn remaining_ms(&self) -> i64 {
        self.duration_ms
            .saturating_sub(self.position_ms.max(0))
            .max(0)
    }
}

const LINK_KEY: &str = "tdeeeg-video-note-link";
const VISIBLE_KEY: &str = "tdeeeg-video-note-visible";

/// 发布本帧快照（App 每帧调用；没有会话时写 `None`）。
pub fn set(ctx: &egui::Context, link: Option<Link>) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique(LINK_KEY), link));
}

/// 取当前快照：只有消息 id 对得上才返回（别的会话不会影响这条消息的画面）。
pub fn get(ctx: &egui::Context, message_id: u64) -> Option<Link> {
    ctx.data(|data| data.get_temp::<Option<Link>>(egui::Id::unique(LINK_KEY)))
        .flatten()
        .filter(|link| link.message_id == message_id)
}

/// 消息部件画到圆视频时登记一次（同一帧可能有多条圆视频在视口里）。
pub fn mark_visible(ctx: &egui::Context, message_id: u64) {
    ctx.data_mut(|data| {
        let mut ids = data
            .get_temp::<Vec<u64>>(egui::Id::unique(VISIBLE_KEY))
            .unwrap_or_default();
        if !ids.contains(&message_id) {
            ids.push(message_id);
        }
        data.insert_temp(egui::Id::unique(VISIBLE_KEY), ids);
    });
}

/// App 每帧取走上一步登记的可见圆视频：不在名单里的会话直接回收（滚出视口就停）。
pub fn take_visible(ctx: &egui::Context) -> Vec<u64> {
    ctx.data_mut(|data| {
        data.remove_temp::<Vec<u64>>(egui::Id::unique(VISIBLE_KEY))
            .unwrap_or_default()
    })
}

/// 圆盘贴图的分段数：128pt 直径下每段约 1.5pt，肉眼就是圆。
const SEGMENTS: usize = 256;
/// 边缘羽化带宽度（pt）：外圈顶点 alpha=0，露出下面的圆形底，避免网格边缘出现锯齿。
const EDGE_FEATHER: f32 = 1.25;

/// 把一张方形贴图按内切圆铺到 `rect`：圆心 + 内圈（不透明）+ 外圈（透明羽化）。
///
/// 直接 `painter.image` 画出来是方的；用 `Mesh` 逐顶点给 uv 才能裁成圆。uv 取
/// `0.5 + 0.5 × (相对圆心的偏移 / 半径)`，也就是把方图的内切圆映射到圆盘上——
/// 圆视频素材本身就是方图，正方形采样不会拉伸；非正方形源也只是轻微裁切，不会变形。
pub fn circle_mesh(rect: Rect, texture_id: egui::TextureId) -> Mesh {
    let center = rect.center();
    let radius = rect.width().min(rect.height()) * 0.5;
    let uv_at = |pos: Pos2| {
        if radius <= 0.0 {
            Pos2::new(0.5, 0.5)
        } else {
            Pos2::new(
                0.5 + 0.5 * (pos.x - center.x) / radius,
                0.5 + 0.5 * (pos.y - center.y) / radius,
            )
        }
    };
    let mut mesh = Mesh::with_texture(texture_id);
    mesh.vertices.push(egui::epaint::Vertex {
        pos: center,
        uv: Pos2::new(0.5, 0.5),
        color: Color32::WHITE,
    });
    let inner = (radius - EDGE_FEATHER).max(0.0);
    for index in 0..SEGMENTS {
        let angle = std::f32::consts::TAU * index as f32 / SEGMENTS as f32;
        let pos = center + Vec2::new(angle.cos(), angle.sin()) * inner;
        mesh.vertices.push(egui::epaint::Vertex {
            pos,
            uv: uv_at(pos),
            color: Color32::WHITE,
        });
    }
    for index in 0..SEGMENTS {
        let angle = std::f32::consts::TAU * index as f32 / SEGMENTS as f32;
        let pos = center + Vec2::new(angle.cos(), angle.sin()) * radius;
        mesh.vertices.push(egui::epaint::Vertex {
            pos,
            uv: uv_at(pos),
            color: Color32::TRANSPARENT,
        });
    }
    // 顶点色是**预乘** alpha：白色不透明 → 透明黑，插值出来的就是白色预乘、alpha 渐变，
    // 不会在边缘描一圈黑边。
    let inner_base = 1;
    let outer_base = 1 + SEGMENTS;
    for index in 0..SEGMENTS {
        let next = (index + 1) % SEGMENTS;
        let a = (inner_base + index) as u32;
        let b = (inner_base + next) as u32;
        let c = (outer_base + index) as u32;
        let d = (outer_base + next) as u32;
        mesh.add_triangle(0, a, b);
        mesh.add_triangle(a, c, d);
        mesh.add_triangle(a, d, b);
    }
    mesh
}

/// 画一帧圆形画面（贴图按内切圆采样，边缘羽化到下面的圆形底上）。
pub fn paint_frame(painter: &egui::Painter, rect: Rect, texture: &TextureHandle) {
    if rect.width() < 1.0 || rect.height() < 1.0 {
        return;
    }
    painter.add(egui::Shape::mesh(circle_mesh(rect, texture.id())));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_is_scoped_to_its_message() {
        let ctx = egui::Context::default();
        set(&ctx, None);
        assert!(get(&ctx, 1).is_none());
        set(
            &ctx,
            Some(Link {
                message_id: 7,
                playing: true,
                position_ms: 1_000,
                duration_ms: 4_000,
                frame: None,
            }),
        );
        let link = get(&ctx, 7).expect("同一消息要拿到快照");
        assert!(link.playing);
        assert_eq!(link.ratio(), 0.25);
        assert_eq!(link.remaining_ms(), 3_000);
        assert!(get(&ctx, 8).is_none(), "别的消息不能拿到这条会话");
    }

    #[test]
    fn unknown_duration_keeps_zero_progress() {
        let ctx = egui::Context::default();
        set(
            &ctx,
            Some(Link {
                message_id: 1,
                playing: true,
                position_ms: 900,
                duration_ms: 0,
                frame: None,
            }),
        );
        let link = get(&ctx, 1).expect("快照应在");
        assert_eq!(link.ratio(), 0.0);
        assert_eq!(link.remaining_ms(), 0);
    }

    #[test]
    fn visible_ids_are_collected_once_and_drained() {
        let ctx = egui::Context::default();
        mark_visible(&ctx, 3);
        mark_visible(&ctx, 3);
        mark_visible(&ctx, 5);
        assert_eq!(take_visible(&ctx), vec![3, 5]);
        assert!(take_visible(&ctx).is_empty(), "取走后本帧不再有可见登记");
    }

    #[test]
    fn circle_mesh_stays_inside_the_disc_and_feathers_the_edge() {
        let rect = Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::splat(128.0));
        let mesh = circle_mesh(rect, egui::TextureId::Managed(0));
        let center = rect.center();
        let radius = 64.0;
        assert_eq!(mesh.vertices.len(), 1 + 2 * SEGMENTS);
        assert!(mesh.indices.len() > 0);
        for (index, vertex) in mesh.vertices.iter().enumerate() {
            let distance = (vertex.pos - center).length();
            assert!(
                distance <= radius + 0.01,
                "顶点 #{index} 跑到圆外：{distance} > {radius}"
            );
            assert!(vertex.uv.x >= 0.0 && vertex.uv.x <= 1.0);
            assert!(vertex.uv.y >= 0.0 && vertex.uv.y <= 1.0);
        }
        assert_eq!(mesh.vertices[0].uv, Pos2::new(0.5, 0.5));
        // 内圈不透明、外圈全透明：边缘靠插值羽化。
        assert_eq!(mesh.vertices[1].color, Color32::WHITE);
        assert_eq!(mesh.vertices[1 + SEGMENTS].color, Color32::TRANSPARENT);
        for index in &mesh.indices {
            assert!((*index as usize) < mesh.vertices.len());
        }
    }
}
