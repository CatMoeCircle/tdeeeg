//! 加载指示器：ldrs v1.1.9 的 6 种 loader（几何取自其 SVG path；MIT License，见 THIRD_PARTY.md）。
//!
//! 六种元素实现：{ring2,squircle,square,reuleaux,infinity,trefoil}。
//! - 每种 loader 用 SVG path（50x50 用户单位）+ CSS keyframes：
//!   ring2 是 0.8s linear 整体旋转；其余是 stroke-dasharray 固定、stroke-dashoffset
//!   线性移动（square/squircle/trefoil 0→-100，reuleaux/infinity 0→+100）。
//! - track = 同一条 path，透明度 = bg-opacity(0.1)；car = 虚线，stroke-linecap: round。
//! - LoaderIndicator 参数：不定态 stroke-length = 0.01；确定性进度 = progress；
//!   外观页预览固定 progress=0.55、size=34、color=#3b82f6。

use std::sync::OnceLock;
use std::time::Duration;

use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Ui, Vec2};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Ring2,
    Squircle,
    Square,
    Reuleaux,
    Infinity,
    Trefoil,
}

impl Style {
    pub fn all() -> &'static [Style] {
        &[
            Style::Ring2,
            Style::Squircle,
            Style::Square,
            Style::Reuleaux,
            Style::Infinity,
            Style::Trefoil,
        ]
    }

    /// STYLE_MAP 默认尺寸（px）。
    pub fn default_size(self) -> f32 {
        match self {
            Style::Ring2 => 40.0,
            Style::Squircle => 37.0,
            Style::Square => 35.0,
            Style::Reuleaux => 37.0,
            Style::Infinity => 55.0,
            Style::Trefoil => 40.0,
        }
    }

    /// STYLE_MAP 默认描边宽度。
    pub fn default_stroke(self) -> f32 {
        match self {
            Style::Ring2 | Style::Squircle | Style::Square | Style::Reuleaux => 5.0,
            Style::Infinity | Style::Trefoil => 4.0,
        }
    }

    /// STYLE_MAP speed（秒/圈）。
    pub fn speed(self) -> f32 {
        match self {
            Style::Ring2 => 0.8,
            Style::Squircle => 0.9,
            Style::Square => 1.2,
            Style::Reuleaux => 1.2,
            Style::Infinity => 1.3,
            Style::Trefoil => 1.4,
        }
    }

    /// 不定态 stroke-length（LoaderIndicator cfg.indeterminate）。
    pub fn indeterminate(self) -> f32 {
        0.01
    }

    pub fn bg_opacity(self) -> u8 {
        26 // 0.1 * 255
    }

    fn unit_path(self) -> Option<&'static PathGeom> {
        static CACHE: OnceLock<Vec<PathGeom>> = OnceLock::new();
        let cache = CACHE.get_or_init(|| {
            Style::all()
                .iter()
                .map(|s| match s {
                    Style::Squircle => PathGeom::parse(
                        "M0.5,25C0.5,7.8 7.8,0.5 25,0.5S49.5,7.8 49.5,25S42.2,49.5 25,49.5S0.5,42.2 0.5,25",
                        true,
                    ),
                    Style::Reuleaux => PathGeom::parse(
                        "M49.5,42.9c0-18.1-9.9-34-24.5-42.4C10.4,9 0.5,24.8 0.5,42.9c7.2,4.2 15.6,6.6 24.5,6.6S42.3,47.1 49.5,42.9z",
                        true,
                    ),
                    Style::Infinity => PathGeom::parse(
                        "M26.7,12.2c3.5,3.4 7.4,7.8 12.7,7.8c5.5,0 9.6-4.4 9.6-9.5C49,5 45.1,1 39.8,1c-5.5,0-9.5,4.2-13.1,7.8l-3.4,3.3c-3.6,3.6-7.6,7.8-13.1,7.8C4.9,20 1,16 1,10.5C1,5.4 5.1,1 10.6,1c5.3,0 9.2,4.5 12.7,7.8L26.7,12.2z",
                        true,
                    ),
                    Style::Trefoil => PathGeom::parse(
                        "M37.2,23.4c0,9.1-4.9,17-12.3,21.2c-3.6,2.1-7.8,3.3-12.3,3.3c-4.5,0-8.6-1.2-12.2-3.3c0-9.1 4.9-16.9 12.3-21.2c3.6-2.1 7.8-3.3 12.2-3.3S33.6,21.3 37.2,23.4c7.3,4.2 12.2,12.1 12.3,21.2c-3.6,2.1-7.8,3.3-12.2,3.3c-4.5,0-8.6-1.2-12.3-3.3c-7.3-4.2-12.2-12.1-12.2-21.2c0-9.1 4.9-17 12.2-21.2C32.3,6.4 37.2,14.3 37.2,23.4z",
                        true,
                    ),
                    _ => PathGeom::parse("M0,0", true),
                })
                .collect()
        });
        self.unit_index().and_then(|i| cache.get(i))
    }

    fn unit_index(self) -> Option<usize> {
        Style::all().iter().position(|s| *s == self)
    }
}

/// stroke 自动缩放（LoaderIndicator.resolveStroke）：
/// 按 size/默认 size 等比缩放，下限随尺寸收紧，上限 = 默认粗细，0.5 步进。
pub fn resolve_stroke(style: Style, size: f32) -> f32 {
    let default_size = style.default_size();
    let default_stroke = style.default_stroke();
    let scaled = default_stroke * (size / default_size);
    let min_stroke = if size <= 14.0 {
        1.25
    } else if size <= 22.0 {
        1.5
    } else {
        2.0
    };
    let stroke = scaled.max(min_stroke).min(default_stroke);
    (stroke * 2.0).round() / 2.0
}

/// 绘制指定样式；progress = Some(0..1) 为确定性进度，None 为不定态。
pub fn paint(ui: &Ui, style: Style, rect: Rect, color: Color32, size: f32, progress: Option<f32>) {
    let size = size.max(6.0);
    let stroke_w = resolve_stroke(style, size);
    let t = ui.input(|i| i.time) as f32;
    let frac = (t / style.speed()).fract();
    let dash_frac = progress.unwrap_or(style.indeterminate()).clamp(0.01, 1.0);
    let painter = ui.painter();
    let track =
        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), style.bg_opacity());
    let center = rect.center();

    match style {
        Style::Ring2 => {
            // SVG：viewBox 居中，圆半径 = size/2 - stroke/2；track 整圆；
            // car 虚线按 container 旋转（0.8s linear 一圈）。
            let radius = (size * 0.5 - stroke_w * 0.5).max(1.0);
            painter.circle_stroke(center, radius, Stroke::new(stroke_w, track));
            let mut pts = circle_points(center, radius, 180);
            let angle = frac * std::f32::consts::TAU;
            for p in &mut pts {
                let d = *p - center;
                let (s, c) = angle.sin_cos();
                *p = center + Vec2::new(d.x * c - d.y * s, d.x * s + d.y * c);
            }
            stroke_patterned(painter, &pts, true, stroke_w, color, dash_frac, 0.0, 1.0);
        }
        Style::Square => {
            // SVG rect：x=y=stroke/2，宽高 = size - stroke/2（右侧略溢出）。
            let half = stroke_w * 0.5;
            let side = (size - half).max(1.0);
            let min = Pos2::new(center.x - size * 0.5 + half, center.y - size * 0.5 + half);
            let pts = vec![
                min,
                Pos2::new(min.x + side, min.y),
                Pos2::new(min.x + side, min.y + side),
                Pos2::new(min.x, min.y + side),
                min,
            ];
            stroke_polyline(painter, &pts, stroke_w, track);
            stroke_patterned(painter, &pts, true, stroke_w, color, dash_frac, 0.0, -frac);
        }
        _ => {
            let Some(unit) = style.unit_path() else {
                return;
            };
            let scale = size / 50.0;
            let h = if style == Style::Infinity {
                size * (2.1 / 5.0)
            } else {
                size
            };
            let origin = Pos2::new(center.x - size * 0.5, center.y - h * 0.5);
            let pts: Vec<Pos2> = unit
                .points
                .iter()
                .map(|p| origin + Vec2::new(p.x * scale, p.y * scale))
                .collect();
            stroke_polyline(painter, &pts, stroke_w, track);
            let dir = match style {
                Style::Reuleaux | Style::Infinity => 1.0,
                _ => -1.0,
            };
            stroke_patterned(
                painter,
                &pts,
                unit.closed,
                stroke_w,
                color,
                dash_frac,
                0.0,
                frac * dir,
            );
        }
    }
    // 外观页同时有 6 个预览 loader，裸 request_repaint() 会让 egui 每帧都被立刻拉起
    // 重绘（几百 fps），每帧还要重采样 6 条路径 + 重跑页头毛玻璃，直接把页面拖卡。
    // 只请求下一次重绘的时间下限，30fps 对 0.8~1.4s 一圈的动画足够顺滑。
    // 登录页的 spinner 自己另有 16ms 的 request_repaint_after，那边仍是 60fps。
    ui.ctx().request_repaint_after(Duration::from_millis(33));
}

/// 不定态（全局 spinner）：ring2，参数保持一致。
pub fn paint_indeterminate(ui: &Ui, rect: Rect, color: Color32) {
    let size = rect.width().max(12.0);
    paint(ui, Style::Ring2, rect, color, size, None);
}

fn circle_points(center: Pos2, radius: f32, segments: usize) -> Vec<Pos2> {
    (0..=segments)
        .map(|i| {
            let a = std::f32::consts::TAU * i as f32 / segments as f32;
            center + Vec2::new(a.cos() * radius, a.sin() * radius)
        })
        .collect()
}

fn stroke_polyline(painter: &egui::Painter, pts: &[Pos2], width: f32, color: Color32) {
    if pts.len() >= 2 {
        painter.add(egui::Shape::line(pts.to_vec(), Stroke::new(width, color)));
    }
}

/// 按 stroke-dasharray/stroke-dashoffset 画虚线（pathlength = 100）：
/// dash_frac = 实线占整条 path 的比例；offset_frac ∈ [-1,1]，负方向对应offset -100。
/// 以 ~0.8px 步长沿 path 采样，段与段之间用小圆模拟 stroke-linecap: round。
fn stroke_patterned(
    painter: &egui::Painter,
    pts: &[Pos2],
    closed: bool,
    width: f32,
    color: Color32,
    dash_frac: f32,
    _offset_percent: f32,
    offset_frac: f32,
) {
    if pts.len() < 2 {
        return;
    }
    let mut path: Vec<Pos2> = pts.to_vec();
    if closed {
        if let (Some(first), Some(last)) = (pts.first().copied(), pts.last().copied()) {
            if first.distance(last) > 0.01 {
                path.push(first);
            }
        }
    }
    let mut cum = Vec::with_capacity(path.len());
    let mut total = 0.0_f32;
    cum.push(0.0);
    for w in path.windows(2) {
        total += w[0].distance(w[1]);
        cum.push(total);
    }
    if total <= 0.01 {
        return;
    }
    let dash_len = (dash_frac * total).max(0.01);
    let shift = offset_frac * total;
    let step = (total / 220.0).clamp(0.5, 1.5);
    let sample = |target: f32| -> Pos2 {
        let target = target.clamp(0.0, total);
        // 6 个 loader × 每帧 ~200 次采样 × ~180 段 = 二十万次比较，白烧 CPU。
        let mut lo = 1usize;
        let mut hi = cum.len() - 1;
        while lo < hi {
            let mid = (lo + hi) / 2;
            if cum[mid] < target {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let i = lo;
        let seg_len = (cum[i] - cum[i - 1]).max(1e-5);
        let f = ((target - cum[i - 1]) / seg_len).clamp(0.0, 1.0);
        path[i - 1] + (path[i] - path[i - 1]) * f
    };
    // 逐段采样：实线段要沿 path 曲率画折线，不能只连两端点（否则圆弧/方圆/三叶会变成直线弦）。
    let mut run: Vec<Pos2> = Vec::new();
    let mut s = 0.0_f32;
    while s <= total + step * 0.5 {
        let clamped = s.min(total);
        let pattern_pos = (clamped + shift).rem_euclid(total.max(1e-5));
        let on = pattern_pos < dash_len;
        if on {
            let p = sample(clamped);
            if run.last().map(|q| q.distance(p) > 0.01).unwrap_or(true) {
                run.push(p);
            }
        } else if !run.is_empty() {
            flush_run(painter, &run, width, color);
            run.clear();
        }
        s += step;
    }
    if !run.is_empty() {
        flush_run(painter, &run, width, color);
    }
}

fn flush_run(painter: &egui::Painter, run: &[Pos2], width: f32, color: Color32) {
    if run.len() >= 2 {
        painter.add(egui::Shape::line(run.to_vec(), Stroke::new(width, color)));
    }
    if let (Some(first), Some(last)) = (run.first(), run.last()) {
        painter.circle_filled(*first, width * 0.5, color);
        painter.circle_filled(*last, width * 0.5, color);
    }
}

// ── 极简 SVG path 解析（仅支持 ldrs 用到的命令）────────────────

struct PathGeom {
    points: Vec<Pos2>,
    closed: bool,
}

impl PathGeom {
    fn parse(d: &str, closed: bool) -> Self {
        let tokens = tokenize(d);
        let mut points = Vec::new();
        let mut cur = Pos2::ZERO;
        let mut start = Pos2::ZERO;
        let mut last_ctrl: Option<Pos2> = None;
        let mut last_cmd = ' ';
        let mut i = 0;
        let mut cmd = ' ';
        while i < tokens.len() {
            let tok = &tokens[i];
            if tok
                .chars()
                .next()
                .map(|c| c.is_ascii_alphabetic())
                .unwrap_or(false)
            {
                // 上一行刚判过首字符是字母：这里按 None 兜底，不 panic（H12）。
                let Some(first) = tok.chars().next() else {
                    i += 1;
                    continue;
                };
                cmd = first;
                i += 1;
                if cmd == 'z' || cmd == 'Z' {
                    cur = start;
                    last_ctrl = None;
                    last_cmd = 'z';
                    continue;
                }
            }
            let mut num = || -> f32 {
                let v = tokens
                    .get(i)
                    .and_then(|t| t.parse::<f32>().ok())
                    .unwrap_or(0.0);
                i += 1;
                v
            };
            match cmd {
                'M' | 'm' => {
                    let mut x = num();
                    let mut y = num();
                    if cmd == 'm' {
                        x += cur.x;
                        y += cur.y;
                    }
                    cur = Pos2::new(x, y);
                    start = cur;
                    points.push(cur);
                    cmd = if cmd == 'M' { 'L' } else { 'l' };
                    last_ctrl = None;
                }
                'L' | 'l' => {
                    let mut x = num();
                    let mut y = num();
                    if cmd == 'l' {
                        x += cur.x;
                        y += cur.y;
                    }
                    cur = Pos2::new(x, y);
                    points.push(cur);
                    last_ctrl = None;
                }
                'H' | 'h' => {
                    let mut x = num();
                    if cmd == 'h' {
                        x += cur.x;
                    }
                    cur.x = x;
                    points.push(cur);
                    last_ctrl = None;
                }
                'V' | 'v' => {
                    let mut y = num();
                    if cmd == 'v' {
                        y += cur.y;
                    }
                    cur.y = y;
                    points.push(cur);
                    last_ctrl = None;
                }
                'C' | 'c' => {
                    let (mut x1, mut y1, mut x2, mut y2, mut x, mut y) =
                        (num(), num(), num(), num(), num(), num());
                    if cmd == 'c' {
                        x1 += cur.x;
                        y1 += cur.y;
                        x2 += cur.x;
                        y2 += cur.y;
                        x += cur.x;
                        y += cur.y;
                    }
                    let c1 = Pos2::new(x1, y1);
                    let c2 = Pos2::new(x2, y2);
                    let p = Pos2::new(x, y);
                    flatten_cubic(&mut points, cur, c1, c2, p);
                    last_ctrl = Some(c2);
                    cur = p;
                }
                'S' | 's' => {
                    let (mut x2, mut y2, mut x, mut y) = (num(), num(), num(), num());
                    if cmd == 's' {
                        x2 += cur.x;
                        y2 += cur.y;
                        x += cur.x;
                        y += cur.y;
                    }
                    let c1 = match last_cmd {
                        'C' | 'c' | 'S' | 's' => last_ctrl.map(|c| cur + (cur - c)).unwrap_or(cur),
                        _ => cur,
                    };
                    let c2 = Pos2::new(x2, y2);
                    let p = Pos2::new(x, y);
                    flatten_cubic(&mut points, cur, c1, c2, p);
                    last_ctrl = Some(c2);
                    cur = p;
                }
                'Q' | 'q' => {
                    let (mut x1, mut y1, mut x, mut y) = (num(), num(), num(), num());
                    if cmd == 'q' {
                        x1 += cur.x;
                        y1 += cur.y;
                        x += cur.x;
                        y += cur.y;
                    }
                    let c1 = Pos2::new(x1, y1);
                    let p = Pos2::new(x, y);
                    flatten_quad(&mut points, cur, c1, p);
                    last_ctrl = Some(c1);
                    cur = p;
                }
                'T' | 't' => {
                    let (mut x, mut y) = (num(), num());
                    if cmd == 't' {
                        x += cur.x;
                        y += cur.y;
                    }
                    let c1 = match last_cmd {
                        'Q' | 'q' | 'T' | 't' => last_ctrl.map(|c| cur + (cur - c)).unwrap_or(cur),
                        _ => cur,
                    };
                    let p = Pos2::new(x, y);
                    flatten_quad(&mut points, cur, c1, p);
                    last_ctrl = Some(c1);
                    cur = p;
                }
                _ => {
                    i += 1;
                }
            }
            last_cmd = cmd;
        }
        Self { points, closed }
    }
}

fn tokenize(d: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in d.chars() {
        if ch.is_ascii_alphabetic() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            out.push(ch.to_string());
        } else if ch == ' ' || ch == ',' || ch == '\n' || ch == '\t' {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else if (ch == '-' || ch == '+') && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
            cur.push(ch);
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn flatten_cubic(out: &mut Vec<Pos2>, p0: Pos2, c1: Pos2, c2: Pos2, p1: Pos2) {
    const N: usize = 32;
    for i in 1..=N {
        let t = i as f32 / N as f32;
        let u = 1.0 - t;
        let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
        out.push(Pos2::new(
            p0.x * a + c1.x * b + c2.x * c + p1.x * d,
            p0.y * a + c1.y * b + c2.y * c + p1.y * d,
        ));
    }
}

fn flatten_quad(out: &mut Vec<Pos2>, p0: Pos2, c: Pos2, p1: Pos2) {
    const N: usize = 24;
    for i in 1..=N {
        let t = i as f32 / N as f32;
        let u = 1.0 - t;
        let (a, b, d) = (u * u, 2.0 * u * t, t * t);
        out.push(Pos2::new(
            p0.x * a + c.x * b + p1.x * d,
            p0.y * a + c.y * b + p1.y * d,
        ));
    }
}

// 供页面/全局 spinner 复用：把设置里的枚举映射到这里的 Style。
pub fn from_loading_style(style: crate::settings::LoadingStyle) -> Style {
    match style {
        crate::settings::LoadingStyle::Ring2 => Style::Ring2,
        crate::settings::LoadingStyle::Squircle => Style::Squircle,
        crate::settings::LoadingStyle::Square => Style::Square,
        crate::settings::LoadingStyle::Reuleaux => Style::Reuleaux,
        crate::settings::LoadingStyle::Infinity => Style::Infinity,
        crate::settings::LoadingStyle::Trefoil => Style::Trefoil,
    }
}

/// 外观页预览固定色。
pub fn preview_color() -> Color32 {
    Color32::from_rgb(0x3b, 0x82, 0xf6)
}
