//! 调试模式（`settings.advanced.debug_mode`）的标题栏 HUD。
//!
//! 在标题栏左侧组之后、窗口按钮之前画读数：CPU / 内存 / 帧率 / 帧耗时 / 运行时长 /
//! 进程 id。字号与标题栏的应用名一致（14pt）；宽度够就单行，不够才折成两行 11pt
//! 小字（32pt 标题栏塞不下两行 14pt）。

use eframe::egui::{Color32, FontId, Pos2, Rect, Ui};

use crate::theme;

/// 单行字号：与标题栏的应用名（TDEEEG）同字号。
const FONT_SIZE: f32 = 14.0;
/// 折行后的字号：两行 14pt 会超出标题栏高度，退一档。
const WRAPPED_FONT_SIZE: f32 = 11.0;
/// 两行之间的间距。
const LINE_GAP: f32 = 1.0;
/// 与窗口按钮之间留的空隙。
const EDGE_PAD: f32 = 10.0;
/// 灰字透明度：背景层读数，不能抢标题栏的注意力，但 2× 屏上也要读得清。
const ALPHA: u8 = 180;
/// 各读数之间的间隔。
const SEGMENT_GAP: &str = "   ";

/// 标题栏 HUD 的只读读数（UI 侧 DTO，由 app 层的 `PerfMonitor` 填好）。
#[derive(Clone, Copy, Debug, Default)]
pub struct DebugHudData {
    /// 进程 CPU 占用（整机 0–100%）。
    pub cpu_percent: f32,
    /// 进程常驻内存（字节）。
    pub mem_bytes: u64,
    /// 平滑后的帧耗时（毫秒）；FPS 由它反算。
    pub frame_ms: f32,
    /// 进程运行时长。
    pub uptime: std::time::Duration,
    /// 进程 id。
    pub pid: u32,
    /// 逻辑核心数。
    pub cores: u32,
}

/// 在标题栏左侧组之后画调试读数。`left` = 左侧组右缘，`right_limit` = 窗口按钮左缘。
pub fn paint(ui: &Ui, bar: Rect, left: f32, right_limit: f32, data: &DebugHudData) {
    let clip = Rect::from_min_max(
        Pos2::new(left, bar.top()),
        Pos2::new((right_limit - EDGE_PAD).max(left), bar.bottom()),
    );
    if clip.width() <= 1.0 {
        return;
    }
    let color = hud_color();
    let painter = ui.painter().with_clip_rect(clip);
    let segments = segments(data);

    // 单行：和标题同字号，宽度够就不折行。
    let font = FontId::proportional(FONT_SIZE);
    let one_line = segments.join(SEGMENT_GAP);
    let galley = painter.layout_no_wrap(one_line, font, color);
    if galley.size().x <= clip.width() {
        let y = bar.center().y - galley.size().y * 0.5;
        painter.galley(Pos2::new(left, y), galley, color);
        return;
    }

    // 折行：14pt 两行放不进标题栏高度，退到 11pt 两行；仍放不下就由 clip 裁掉。
    let font = theme::mono_font(WRAPPED_FONT_SIZE);
    let gap_w = painter
        .layout_no_wrap(SEGMENT_GAP.to_owned(), font.clone(), color)
        .size()
        .x;
    let mut widths = Vec::with_capacity(segments.len());
    for segment in &segments {
        widths.push(
            painter
                .layout_no_wrap(segment.clone(), font.clone(), color)
                .size()
                .x,
        );
    }
    let mut split = 0;
    let mut used = 0.0;
    for (i, width) in widths.iter().enumerate() {
        let add = width + if i == 0 { 0.0 } else { gap_w };
        if i > 0 && used + add > clip.width() {
            break;
        }
        used += add;
        split = i + 1;
    }
    if split == 0 || split >= segments.len() {
        split = (segments.len() + 1) / 2;
    }
    let first = painter.layout_no_wrap(segments[..split].join(SEGMENT_GAP), font.clone(), color);
    let second = painter.layout_no_wrap(segments[split..].join(SEGMENT_GAP), font, color);
    let total_h = first.size().y + LINE_GAP + second.size().y;
    let y = (bar.center().y - total_h * 0.5).max(bar.top());
    painter.galley(Pos2::new(left, y), first.clone(), color);
    painter.galley(
        Pos2::new(left, y + first.size().y + LINE_GAP),
        second,
        color,
    );
}

/// 读数按「指标 + 值」切成段，宽度不够时按段折行（不会把一个数字拆开）。
fn segments(data: &DebugHudData) -> Vec<String> {
    // FPS 由平滑后的帧耗时反算：两个读数分开做 EMA 会出现「FPS 60 /
    // FRAME 29.8ms」这种自相矛盾的数字。
    let fps = if data.frame_ms > 0.0 {
        1000.0 / data.frame_ms
    } else {
        0.0
    };
    vec![
        format!("CPU {:.1}%", data.cpu_percent),
        format!("MEM {}", format_mem(data.mem_bytes)),
        format!("FPS {fps:.0}"),
        format!("FRAME {:.1}ms", data.frame_ms),
        format!("UPTIME {}", format_uptime(data.uptime)),
        format!("PID {}", data.pid),
        format!("{} cores", data.cores),
    ]
}

/// 灰字：主题的中性灰 + 半透明，明暗主题都压得住又不抢标题栏。
fn hud_color() -> Color32 {
    let grey = theme::text_muted();
    Color32::from_rgba_unmultiplied(grey.r(), grey.g(), grey.b(), ALPHA)
}

fn format_mem(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.1}GB", mb / 1024.0)
    } else {
        format!("{mb:.0}MB")
    }
}

fn format_uptime(uptime: std::time::Duration) -> String {
    let secs = uptime.as_secs();
    if secs >= 3600 {
        format!("{}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60)
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_switches_to_gb_above_1024() {
        assert_eq!(format_mem(512 * 1024 * 1024), "512MB");
        assert_eq!(format_mem(1536 * 1024 * 1024), "1.5GB");
    }

    #[test]
    fn uptime_switches_to_hours() {
        assert_eq!(format_uptime(std::time::Duration::from_secs(65)), "1:05");
        assert_eq!(
            format_uptime(std::time::Duration::from_secs(3725)),
            "1:02:05"
        );
    }
}
