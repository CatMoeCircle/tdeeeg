//! 连接状态文案 + 三点渐现动画。
//!
//! 在连接异常时把标题栏应用名和会话页头副标题
//! 换成连接状态文案，并在文案后面追加三个逐点渐现的
//! 点号。周期 1.4s、相邻点延迟
//! 0.35s、0% / 60% / 100% 透明、30% 全显。两处页面共用这一份绘制。

use eframe::egui::{self, Color32, Painter, Pos2, Rect, Ui, Vec2};

/// CSS `animation: dot-fade 1.4s infinite` 的周期（秒）。
const PERIOD: f64 = 1.4;
/// CSS `.dot-2 { animation-delay: 0.35s }` 的相邻点相位差（秒）。
const STAGGER: f64 = 0.35;
/// 点号个数（模板里的 dot-1 / dot-2 / dot-3）。
const DOTS: usize = 3;

/// 单个点号在 `now` 时刻的透明度（等价于 CSS `@keyframes dot-fade`）
/// （0% 全透明 → 30% 全显 → 60% 全透明，段内线性，之后保持透明）。
fn dot_alpha(now: f64, index: usize) -> f32 {
    let phase = ((now - index as f64 * STAGGER) % PERIOD + PERIOD) % PERIOD / PERIOD;
    let alpha = if phase <= 0.3 {
        phase / 0.3
    } else if phase <= 0.6 {
        (0.6 - phase) / 0.3
    } else {
        0.0
    };
    alpha as f32
}

/// 「文案 + 三个点号」的总尺寸（宽度含点号），供调用方排版 / 裁切。
pub fn measure(ui: &Ui, text: &str, size: f32) -> Vec2 {
    let font = egui::FontId::proportional(size);
    let text_size = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER)
        .size();
    let dot_w = ui
        .painter()
        .layout_no_wrap(".".to_owned(), font, Color32::PLACEHOLDER)
        .size()
        .x;
    Vec2::new(text_size.x + dot_w * DOTS as f32, text_size.y)
}

/// 画「文案 + 三点动画」：`pos` 为左上角，`clip` 由调用方按页面给（超宽直接裁掉）。
pub fn paint(ui: &Ui, pos: Pos2, text: &str, size: f32, color: Color32, clip: Rect) {
    let font = egui::FontId::proportional(size);
    let painter: Painter = ui.painter().with_clip_rect(clip);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER);
    let mut x = pos.x + galley.size().x;
    painter.galley(pos, galley, color);
    // 三个点各自按 keyframes 取透明度；点号与文案同字体，共享基线。
    let dot = ui
        .painter()
        .layout_no_wrap(".".to_owned(), font, Color32::PLACEHOLDER);
    let now = ui.input(|input| input.time);
    for index in 0..DOTS {
        let (r, g, b, a) = color.to_tuple();
        let tint =
            Color32::from_rgba_unmultiplied(r, g, b, (a as f32 * dot_alpha(now, index)) as u8);
        painter.galley(Pos2::new(x, pos.y), dot.clone(), tint);
        x += dot.size().x;
    }
    // 动画只在画连接状态时跑：按 60fps 的观感逐帧重绘。
    ui.ctx()
        .request_repaint_after(crate::pacing::frame_interval(ui.ctx()));
}
