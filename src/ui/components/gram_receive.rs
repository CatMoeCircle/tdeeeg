//! 收款（QR）弹窗：白卡 = 二维码 + 复制地址按钮，白卡四周是逐字旋转的地址带，
//! 下面一行说明文案。
//!
//! 外壳（对 V5「信息弹窗统一 modal_dialog」的**用户明确要求的例外**）：
//! 钱包收款二维码按自绘面板绘制。
//! 因此本文件不再套 settings_kit::modal_dialog，改为：全站统一 black/55 遮罩 +
//! 蓝渐变面板（168deg 近似为纵向、圆角 26、右上角白色关闭钮）+
//! 面板内白卡（二维码 + 复制地址）+ 绕卡一圈的环形地址 + 底部 white/95 说明。
//! 例外只作用于收款弹窗，全局「信息弹窗统一 modal_dialog」的规则不变。
//! 二维码中央的 3D 钻石（68 / 挖孔 62、可拖拽）本端未实现。
//!
//! 环形地址带的几何与排版：
//! - 路径是圆角矩形，距离 0 在顶边中点、顺时针；
//! - 地址按 4 字符分组，每组末尾补一个 SEPARATOR_WEIGHT 的分隔格，
//!   整条带按总字重均分周长（等宽字体 + 两端对齐），
//!   所以每个字形落在周长的固定比例上，与实际字宽无关；
//! - 字号跟着格子走：等宽字体的前进宽度约 0.58em，字号 clamp 到 9-14pt。
//!
//! 绘制用 TextShape::with_angle 逐字旋转（与钱包卡片右缘竖排地址同一条路子，
//! 见 settings_wallet::balance 的 with_angle(FRAC_PI_2)），不引入新依赖。
//!
//! 二维码仍走 qr-code-styling（与 ui::components::qr 同一个库、同一套形状参数）：
//! H 级纠错、rounded 点、extra-rounded 定位角、dot 角心、#0b0b0b、静区 margin 12。
//! 中央不再嵌图 / 挖洞：钱包地址码是拿来扫的，纠错余量要留给真实世界的污损。

use eframe::egui::{self, Color32, Pos2, Rect, Sense, Ui, Vec2};
use qr_code_styling::config::{
    BackgroundOptions, Color, CornersDotOptions, CornersSquareOptions, DotsOptions, QROptions,
};
use qr_code_styling::types::{CornerDotType, CornerSquareType, DotType, ErrorCorrectionLevel};
use qr_code_styling::QRCodeStyling;

use crate::theme;
use crate::ui::components::icons;
use crate::ui::components::toast;

/// 面板左右内边距（32）。
const PANEL_PADDING_X: f32 = 32.0;
/// 面板上内边距（40）。
const PANEL_PADDING_TOP: f32 = 40.0;
/// 面板下内边距（20）。
const PANEL_PADDING_BOTTOM: f32 = 20.0;
/// 面板宽 = 舞台 + 左右内边距：宽度只由内容决定。
const PANEL_WIDTH: f32 = STAGE_WIDTH + PANEL_PADDING_X * 2.0;
/// 面板圆角（26）。
const PANEL_RADIUS: f32 = 26.0;
/// 说明文案与舞台的间距（16）。
const ABOUT_GAP: f32 = 16.0;
/// 关闭钮边长（32）。
const CLOSE_SIDE: f32 = 32.0;
/// 关闭钮距面板右上角（10）。
const CLOSE_INSET: f32 = 10.0;
/// 关闭钮图标边长（18）。
const CLOSE_ICON: f32 = 18.0;
/// 面板渐变端点：#3aa5f6 → #1086e4（168deg 近似为纵向）。
///
/// 这是 Gram 钱包的品牌蓝（不跟强调色）；深色主题整体压深一档，
/// 白卡与白字在深色下才不刺眼。渐变是品牌色、不是主题灰，所以用常量而不是 theme::*。
const PANEL_BLUE_TOP: Color32 = Color32::from_rgb(0x3a, 0xa5, 0xf6);
const PANEL_BLUE_BOTTOM: Color32 = Color32::from_rgb(0x10, 0x86, 0xe4);
/// 二维码边长：白色卡片的内宽，卡片和舞台的尺度都由它推出来（232）。
const QR_SIDE: f32 = 232.0;
/// 卡片内边距：二维码四周的白色静区，四边等宽（18）。
const CARD_PADDING: f32 = 18.0;
/// 「复制地址」按钮高度（36）。
const COPY_HEIGHT: f32 = 36.0;
/// 二维码与复制按钮之间的间距（12）。
const COPY_GAP: f32 = 12.0;
/// 卡片宽 = 二维码 + 左右内边距。
const CARD_WIDTH: f32 = QR_SIDE + CARD_PADDING * 2.0;
/// 卡片高 = 上下内边距 + 二维码 + 间距 + 按钮。
const CARD_HEIGHT: f32 = CARD_PADDING * 2.0 + QR_SIDE + COPY_GAP + COPY_HEIGHT;
/// 卡片圆角（18）。
const CARD_RADIUS: f32 = 18.0;
/// 卡片到地址带的间距（20）。
const RING_GAP: f32 = 20.0;
/// 舞台比卡片大一圈：地址带绕着卡片走。
const STAGE_WIDTH: f32 = CARD_WIDTH + RING_GAP * 2.0;
const STAGE_HEIGHT: f32 = CARD_HEIGHT + RING_GAP * 2.0;
/// 路径四边内缩：字形以自身中心落在路径上，留出半个字身（6）。
const RING_INSET: f32 = 6.0;
/// 路径圆角 = 卡片圆角 + 到卡片间距：圆角同心，四角留白才和直边一样（32）。
const RING_RADIUS: f32 = 32.0;
/// 走完一圈要多久（秒）：太快会被读成「加载中」。
const LAP_SECS: f64 = 30.0;
/// 等宽字体的前进宽度（em，0.58）：字号 = 格宽 / 该系数。
const MONO_ADVANCE_EM: f32 = 0.58;
/// 环形地址带字号上下限（9~14）。
const RING_FONT_MIN: f32 = 9.0;
const RING_FONT_MAX: f32 = 14.0;
/// 地址每组字符数（4）。
const RING_GROUP: usize = 4;
/// 组末尾分隔格相对一个字符的宽度（1.5）。
const SEPARATOR_WEIGHT: f32 = 1.5;
/// 复制按钮左侧图标的边长（16）。
const COPY_ICON: f32 = 16.0;
/// 复制按钮图标与文字的间距（6）。
const COPY_ICON_GAP: f32 = 6.0;
/// 复制按钮左右内边距（16）。
const COPY_PAD_X: f32 = 16.0;
/// 说明文案字号（14）。
const ABOUT_SIZE: f32 = 14.0;
/// 二维码静区：白卡的 18pt 内边距就是静区（margin 0）；再留 12 白边会让二维码显得偏小。
const QR_MARGIN: u32 = 0;
/// 二维码码点色。
const QR_DARK: Color = Color::rgb(0x0b, 0x0b, 0x0b);

/// 收款弹窗（资料页钱包大卡的 QR 芯片 / 设置里的 Gram 钱包页共用）。
///
/// 返回 true = 用户请求关闭（点遮罩 / Esc / 标题栏关闭钮 / 底部按钮）。
pub fn show(ctx: &egui::Context, address: &str) -> bool {
    let address = address.trim();
    let copy_label = crate::i18n::tr("WalletCopyAddress", "复制地址");
    let about = crate::i18n::tr("WalletReceiveInfo", "分享您的地址或此二维码以接收 GRAM。");
    let about_color = Color32::from_white_alpha(242);
    let mut copied = false;
    let mut closed = false;
    let screen = ctx.viewport_rect();
    egui::Area::new(egui::Id::unique("wallet_receive"))
        .order(egui::Order::Foreground)
        .fixed_pos(Pos2::ZERO)
        .interactable(true)
        .show(ctx, |ui| {
            let full = Rect::from_min_size(Pos2::ZERO, screen.size());
            // 遮罩：先占满整块挡住下面页面的点击，再画 black/55。
            // allocate_rect 同时把 Area 撑到整屏（否则只画不占位的 Area 会被裁成 0 尺寸），
            // 返回的 Response 就是遮罩点击。
            let backdrop = ui.allocate_rect(full, Sense::click());
            ui.painter()
                .rect_filled(full, 0.0, Color32::from_black_alpha(140));

            // 说明文案先排版：面板高度由它的实际行数决定（换行由宽度决定）。
            let about_galley = ui.painter().layout(
                about.clone(),
                egui::FontId::proportional(ABOUT_SIZE),
                about_color,
                PANEL_WIDTH - PANEL_PADDING_X * 2.0,
            );
            let panel = Rect::from_center_size(
                full.center(),
                Vec2::new(PANEL_WIDTH, panel_height(about_galley.size().y)),
            );
            paint_panel_gradient(ui, panel);

            // 关闭钮：面板右上角白色圆形 ×（距右上角 10 的 32pt 圆钮）。
            let close_rect = Rect::from_center_size(
                Pos2::new(
                    panel.right() - CLOSE_INSET - CLOSE_SIDE * 0.5,
                    panel.top() + CLOSE_INSET + CLOSE_SIDE * 0.5,
                ),
                Vec2::splat(CLOSE_SIDE),
            );
            let close = ui
                .interact(close_rect, ui.scope_id().with("close"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if close.hovered() {
                ui.painter().circle_filled(
                    close_rect.center(),
                    CLOSE_SIDE * 0.5,
                    Color32::from_white_alpha(51),
                );
            }
            icons::paint(
                ui,
                icons::Icon::Close,
                Rect::from_center_size(close_rect.center(), Vec2::splat(CLOSE_ICON)),
                Color32::from_white_alpha(230),
            );
            if close.clicked() {
                closed = true;
            }

            if address.is_empty() {
                // 没有钱包地址：面板里居中提示，不再画白卡。
                let galley = ui.painter().layout_no_wrap(
                    crate::i18n::tr_own("暂无钱包地址"),
                    egui::FontId::proportional(ABOUT_SIZE),
                    about_color,
                );
                ui.painter().galley(
                    Pos2::new(
                        panel.center().x - galley.size().x * 0.5,
                        panel.center().y - galley.size().y * 0.5,
                    ),
                    galley,
                    about_color,
                );
            } else {
                let stage = Rect::from_min_size(
                    Pos2::new(
                        panel.left() + PANEL_PADDING_X,
                        panel.top() + PANEL_PADDING_TOP,
                    ),
                    Vec2::new(STAGE_WIDTH, STAGE_HEIGHT),
                );
                paint_stage(ui, stage, address, &copy_label, &mut copied);
                // 说明：居中、14 号、白 95%。
                ui.painter().galley(
                    Pos2::new(
                        panel.center().x - about_galley.size().x * 0.5,
                        stage.bottom() + ABOUT_GAP,
                    ),
                    about_galley,
                    about_color,
                );
            }

            // 点遮罩关闭（面板内点击不算）；Esc 关闭并消费按键。
            let clicked_outside = backdrop.clicked()
                && ui
                    .ctx()
                    .input(|input| input.pointer.interact_pos())
                    .map(|pos| !panel.contains(pos))
                    .unwrap_or(false);
            let escape =
                ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            if clicked_outside || escape {
                closed = true;
            }
            // 地址带一圈 30 秒，按显示器刷新率持续重绘（帧间隔唯一出处见 pacing）。
            ui.ctx()
                .request_repaint_after(crate::pacing::frame_interval(ui.ctx()));
        });
    if copied {
        ctx.copy_text(address.to_string());
        toast::success(crate::i18n::tr("WalletAddressCopiedShort", "地址已复制"));
    }
    closed
}

/// 面板高度 = 上内边距 + 舞台 + 说明间距 + 说明行高 + 下内边距。
fn panel_height(about_height: f32) -> f32 {
    PANEL_PADDING_TOP + STAGE_HEIGHT + ABOUT_GAP + about_height + PANEL_PADDING_BOTTOM
}

/// 面板蓝渐变：1×64 ramp 贴图 + RectShape 圆角 Brush（与 backdrop 的渐变同一机制）。
///
/// 不能用逐行矩形：圆角边缘会露出直角。品牌渐变是 168deg（略斜），这里按纵向近似，
/// 不会出现色带斜接缝。
fn paint_panel_gradient(ui: &Ui, rect: Rect) {
    let (top, bottom) = if theme::is_dark() {
        (
            theme::blend(PANEL_BLUE_TOP, Color32::BLACK, 0.16),
            theme::blend(PANEL_BLUE_BOTTOM, Color32::BLACK, 0.10),
        )
    } else {
        (PANEL_BLUE_TOP, PANEL_BLUE_BOTTOM)
    };
    let id = egui::Id::unique((
        "wallet-receive-panel-ramp",
        top.to_array(),
        bottom.to_array(),
    ));
    let tex = if let Some(tex) = ui
        .ctx()
        .data(|data| data.get_temp::<egui::TextureHandle>(id))
    {
        tex
    } else {
        const N: usize = 64;
        let mut rgba = Vec::with_capacity(N * 4);
        for index in 0..N {
            let t = index as f32 / (N - 1) as f32;
            let [r, g, b, a] = theme::blend(top, bottom, t).to_srgba_unmultiplied();
            rgba.extend_from_slice(&[r, g, b, a]);
        }
        let tex = ui.ctx().load_texture(
            "wallet-receive-panel",
            egui::ColorImage::from_rgba_unmultiplied([1, N], &rgba),
            egui::TextureOptions::LINEAR,
        );
        ui.ctx().data_mut(|data| data.insert_temp(id, tex.clone()));
        tex
    };
    let mut shape = egui::epaint::RectShape::new(
        rect,
        egui::CornerRadius::same(PANEL_RADIUS as u8),
        Color32::WHITE,
        egui::Stroke::NONE,
        egui::StrokeKind::Inside,
    );
    shape.brush = Some(std::sync::Arc::new(egui::epaint::Brush {
        fill_texture_id: tex.id(),
        uv: Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
    }));
    ui.painter().add(shape);
}

/// 舞台：白卡（二维码 + 复制地址）+ 绕卡一圈、逐字旋转的地址带。
///
/// 舞台固定 308x356，由 show() 摆进面板的上内边距内容区；卡片落在舞台中心，
/// 四周留出的 20pt 就是地址带的位置。
fn paint_stage(ui: &Ui, stage: Rect, address: &str, copy_label: &str, copied: &mut bool) {
    let card = Rect::from_center_size(stage.center(), Vec2::new(CARD_WIDTH, CARD_HEIGHT));

    // 地址带先画：白卡是不透明底，接缝处的字形不会压到二维码上。
    let time = ui.input(|input| input.time);
    let progress = ((time % LAP_SECS) / LAP_SECS) as f32;
    paint_ring(ui, stage, address, progress);

    // 白卡投影（6pt 下偏移、20pt 模糊、12pt 收缩的 40% 深蓝阴影）：几层低 alpha 圆角
    // 矩形近似向下偏移的软阴影，卡片边缘才从蓝面板上「浮」起来。
    for (expand, dy, alpha) in [(10.0_f32, 6.0_f32, 6_u8), (6.0, 5.0, 10), (2.0, 4.0, 14)] {
        ui.painter().rect_filled(
            card.expand(expand).translate(Vec2::new(0.0, dy)),
            CARD_RADIUS + expand,
            Color32::from_black_alpha(alpha),
        );
    }
    // 白色卡片：二维码 + 下方「复制地址」。白底是二维码的物理要求，深浅主题都一样。
    ui.painter().rect_filled(card, CARD_RADIUS, Color32::WHITE);
    let qr = Rect::from_min_size(card.min + Vec2::splat(CARD_PADDING), Vec2::splat(QR_SIDE));
    paint_qr(ui, qr, &qr_payload(address));

    // 复制地址：品牌浅底 + 品牌色文字 + 复制图标（品牌浅底药丸）。
    // 白卡恒为白色，浅底按「白 + 品牌色」混；theme::brand_soft 是页面底色混出来的，
    // 压在纯白卡上会发灰。
    let label = ui.painter().layout_no_wrap(
        copy_label.to_string(),
        egui::FontId::proportional(13.5),
        theme::brand(),
    );
    let pill = Vec2::new(
        COPY_ICON + COPY_ICON_GAP + label.size().x + COPY_PAD_X * 2.0,
        COPY_HEIGHT,
    );
    let pill_rect = Rect::from_center_size(
        Pos2::new(card.center().x, qr.bottom() + COPY_GAP + COPY_HEIGHT * 0.5),
        pill,
    );
    let response = ui
        .interact(
            pill_rect,
            ui.scope_id().with("wallet_receive_copy"),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let fill = theme::blend(
        Color32::WHITE,
        theme::brand(),
        if response.hovered() { 0.20 } else { 0.13 },
    );
    ui.painter().rect_filled(pill_rect, COPY_HEIGHT * 0.5, fill);
    let icon_rect = Rect::from_center_size(
        Pos2::new(
            pill_rect.left() + COPY_PAD_X + COPY_ICON * 0.5,
            pill_rect.center().y,
        ),
        Vec2::splat(COPY_ICON),
    );
    crate::ui::components::icons::paint(
        ui,
        crate::ui::components::icons::Icon::Copy,
        icon_rect,
        theme::brand(),
    );
    ui.painter().galley(
        Pos2::new(
            icon_rect.right() + COPY_ICON_GAP,
            pill_rect.center().y - label.size().y * 0.5,
        ),
        label,
        theme::brand(),
    );
    if response.clicked() {
        *copied = true;
    }
}

/// 沿圆角矩形路径画一圈地址：每个字符落在自己那一格的中点，整条带按 progress 前移。
///
/// progress 0..1 是一圈的进度；字号跟着格宽走，
/// 一个字正好落进一格，字距才不会一会儿稀一会儿挤。
fn paint_ring(ui: &Ui, stage: Rect, address: &str, progress: f32) {
    let path = RingPath::new(STAGE_WIDTH, STAGE_HEIGHT, RING_RADIUS, RING_INSET);
    let repeats = ring_repeat_count(path.length(), address);
    let glyphs = ring_glyphs(address, repeats);
    if glyphs.is_empty() || path.length() <= 0.0 {
        return;
    }
    let cell = ring_cell_width(path.length(), address, repeats);
    let size = if cell > 0.0 {
        (cell / MONO_ADVANCE_EM).clamp(RING_FONT_MIN, RING_FONT_MAX)
    } else {
        RING_FONT_MIN
    };
    let font = egui::FontId::monospace(size);
    // 白字压到 42% 不透明度，当水印用，不抢二维码。
    let color = Color32::from_white_alpha(107);
    // 字形有一半字身落在路径外侧，舞台四边只留了 6pt，裁到舞台外围 8pt 防止溢到弹窗边。
    let painter = ui.painter().with_clip_rect(stage.expand(8.0));
    for glyph in glyphs {
        let distance = (glyph.fraction + progress).rem_euclid(1.0) * path.length();
        let pose = path.evaluate(distance);
        let galley = painter.layout_no_wrap(glyph.ch.to_string(), font.clone(), color);
        // TextShape 的 angle 绕 pos（galley 原点）旋转，所以先把原点从「字的中心」
        // 反推回去：pos = 目标中心 - R(angle) x (半个字身)。
        let center = egui::emath::Rot2::from_angle(pose.angle) * (galley.size() * 0.5);
        let pos = Pos2::new(stage.left() + pose.pos.x, stage.top() + pose.pos.y) - center;
        painter.add(egui::epaint::TextShape::new(pos, galley, color).with_angle(pose.angle));
    }
}

// ── 环形地址带几何 ──────────────────────────────────────────────────────

/// 路径上的一个字形：fraction 是沿周长的比例（0..1）。
#[derive(Debug, Clone, Copy, PartialEq)]
struct RingGlyph {
    ch: char,
    fraction: f32,
}

/// 圆角矩形环路径：距离 0 在顶边中点，顺时针走一圈。
#[derive(Debug, Clone, Copy)]
struct RingPath {
    /// 路径外框左上角（相对舞台）。
    left: f32,
    top: f32,
    w: f32,
    h: f32,
    r: f32,
    /// 水平直边长度（w - 2r，不小于 0）。
    edge_h: f32,
    /// 竖直直边长度（h - 2r，不小于 0）。
    edge_v: f32,
    /// 一个圆角的弧长。
    arc: f32,
    length: f32,
}

impl RingPath {
    fn new(width: f32, height: f32, radius: f32, inset: f32) -> Self {
        let w = (width - inset * 2.0).max(1.0);
        let h = (height - inset * 2.0).max(1.0);
        // 半径下限取 1：evaluate 里按半径换算角位移，0 会除出 NaN。
        let r = radius.max(1.0).min(w.min(h) * 0.5);
        let arc = std::f32::consts::PI * r / 2.0;
        let edge_h = (w - 2.0 * r).max(0.0);
        let edge_v = (h - 2.0 * r).max(0.0);
        Self {
            left: inset,
            top: inset,
            w,
            h,
            r,
            edge_h,
            edge_v,
            arc,
            length: 2.0 * edge_h + 2.0 * edge_v + 4.0 * arc,
        }
    }

    fn length(&self) -> f32 {
        self.length
    }

    /// 圆角上的点：theta = 0 指向 +X，顺时针增加（屏幕坐标 y 向下）。
    fn arc_pose(&self, center_x: f32, center_y: f32, theta: f32) -> RingPose {
        RingPose {
            pos: Pos2::new(
                center_x + theta.cos() * self.r,
                center_y + theta.sin() * self.r,
            ),
            angle: theta + std::f32::consts::FRAC_PI_2,
        }
    }

    /// 弧长 -> 坐标与切线角（相对舞台）。
    fn evaluate(&self, distance: f32) -> RingPose {
        use std::f32::consts::{FRAC_PI_2, PI};
        let mut d = if self.length > 0.0 {
            distance % self.length
        } else {
            0.0
        };
        if d < 0.0 {
            d += self.length;
        }
        let (x, y, w, h, r) = (self.left, self.top, self.w, self.h, self.r);

        // 顶边：中点 -> 右上角。
        let half = self.edge_h * 0.5;
        if d < half {
            return RingPose {
                pos: Pos2::new(x + w * 0.5 + d, y),
                angle: 0.0,
            };
        }
        d -= half;

        if d < self.arc {
            return self.arc_pose(x + w - r, y + r, -FRAC_PI_2 + d / r);
        }
        d -= self.arc;

        // 右边：上 -> 下。
        if d < self.edge_v {
            return RingPose {
                pos: Pos2::new(x + w, y + r + d),
                angle: FRAC_PI_2,
            };
        }
        d -= self.edge_v;

        if d < self.arc {
            return self.arc_pose(x + w - r, y + h - r, d / r);
        }
        d -= self.arc;

        // 底边：右 -> 左。
        if d < self.edge_h {
            return RingPose {
                pos: Pos2::new(x + w - r - d, y + h),
                angle: PI,
            };
        }
        d -= self.edge_h;

        if d < self.arc {
            return self.arc_pose(x + r, y + h - r, FRAC_PI_2 + d / r);
        }
        d -= self.arc;

        // 左边：下 -> 上。
        if d < self.edge_v {
            return RingPose {
                pos: Pos2::new(x, y + h - r - d),
                angle: -FRAC_PI_2,
            };
        }
        d -= self.edge_v;

        if d < self.arc {
            return self.arc_pose(x + r, y + r, PI + d / r);
        }
        d -= self.arc;

        // 顶边：左上角 -> 中点。
        RingPose {
            pos: Pos2::new(x + r + d, y),
            angle: 0.0,
        }
    }
}

/// 路径上一点：坐标（相对舞台）+ 切线角（弧度，0 = 字头朝上、沿 +X 前进）。
#[derive(Debug, Clone, Copy, PartialEq)]
struct RingPose {
    pos: Pos2,
    angle: f32,
}

/// 把地址切成 4 字符一组（大写）。
fn ring_groups(address: &str) -> Vec<String> {
    let upper: Vec<char> = address.trim().to_uppercase().chars().collect();
    upper
        .chunks(RING_GROUP)
        .map(|chunk| chunk.iter().collect())
        .collect()
}

/// 地址沿周长重复几遍合适。
///
/// 带子按字重均分周长，重复次数决定字距：太多会挤成一团，太少会稀得断成几截。
/// 按「一个权重单位约 8.6pt」换算，取最接近整数的重复次数，
/// 上限 4 遍。
fn ring_repeat_count(path_length: f32, address: &str) -> usize {
    let groups = ring_groups(address);
    if groups.is_empty() || path_length <= 0.0 {
        return 1;
    }
    let pass_weight = groups.len() as f32 * (RING_GROUP as f32 + SEPARATOR_WEIGHT);
    let per_pass = pass_weight * 8.6;
    if per_pass <= 0.0 {
        return 1;
    }
    ((path_length / per_pass).round() as usize).clamp(1, 4)
}

/// 一个字符格在路径上的宽度（pt）。
///
/// 字符只有 4 个一组、末组可能不满，所以总字重必须按实际字符数算，
/// 不能拿「组数 x 4」凑——否则末组短的地址算出的格子会偏大，字号跟着偏大。
fn ring_cell_width(path_length: f32, address: &str, repeats: usize) -> f32 {
    let groups = ring_groups(address);
    if groups.is_empty() || path_length <= 0.0 {
        return 0.0;
    }
    let chars: usize = groups.iter().map(|group| group.chars().count()).sum();
    let total_weight =
        repeats.max(1) as f32 * (chars as f32 + groups.len() as f32 * SEPARATOR_WEIGHT);
    if total_weight <= 0.0 {
        0.0
    } else {
        path_length / total_weight
    }
}

/// 把地址排成沿路径的等分格：每个字符一格、每组末尾一个分隔格。
fn ring_glyphs(address: &str, repeats: usize) -> Vec<RingGlyph> {
    let groups = ring_groups(address);
    if groups.is_empty() {
        return Vec::new();
    }
    // (字符, 字重)：分隔格用 None 占位，只占宽度不画字。
    let mut cells: Vec<(Option<char>, f32)> = Vec::new();
    for _ in 0..repeats.max(1) {
        for group in &groups {
            for ch in group.chars() {
                cells.push((Some(ch), 1.0));
            }
            // 每组末尾都补分隔格（包括最后一组），接缝处的间距才和其他组一致。
            cells.push((None, SEPARATOR_WEIGHT));
        }
    }
    let total: f32 = cells.iter().map(|(_, weight)| *weight).sum();
    if total <= 0.0 {
        return Vec::new();
    }
    let mut glyphs = Vec::new();
    let mut cursor = 0.0_f32;
    for (ch, weight) in cells {
        if let Some(ch) = ch {
            // 落在格子的中点（distance = cursor + length / 2）。
            glyphs.push(RingGlyph {
                ch,
                fraction: (cursor + weight * 0.5) / total,
            });
        }
        cursor += weight;
    }
    glyphs
}

/// 二维码内容：/ 分享弹窗一致，用可转账的 ton:// 链接（不是裸地址）。
fn qr_payload(address: &str) -> String {
    let address = address.trim();
    if address.is_empty() {
        String::new()
    } else {
        format!("ton://transfer/{address}")
    }
}

/// 画二维码：纹理按 (数据, 像素尺寸) 缓存在 ctx 里，不逐帧光栅化。
fn paint_qr(ui: &Ui, rect: Rect, data: &str) {
    if data.is_empty() || rect.width() < 8.0 {
        return;
    }
    let target = (rect.width() * ui.ctx().pixels_per_point())
        .round()
        .clamp(96.0, 2048.0) as u32;
    let Some(texture) = qr_texture(ui.ctx(), data, target) else {
        return;
    };
    ui.painter().image(
        texture.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}

/// 生成 / 复用二维码纹理；参数保持一致，只去掉中央图标。
fn qr_texture(ctx: &egui::Context, data: &str, side: u32) -> Option<egui::TextureHandle> {
    let id = egui::Id::unique("gram_receive_qr_texture");
    if let Some((cached, cached_side, texture)) =
        ctx.data(|d| d.get_temp::<(String, u32, egui::TextureHandle)>(id))
    {
        if cached == data && cached_side == side {
            return Some(texture);
        }
    }
    let svg = build(data, side)?.render_svg().ok()?;
    let image = rasterize_svg(&svg, side)?;
    let texture = ctx.load_texture("gram_receive_qr", image, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, (data.to_string(), side, texture.clone())));
    Some(texture)
}

fn build(data: &str, side: u32) -> Option<QRCodeStyling> {
    QRCodeStyling::builder()
        .data(data)
        .size(side)
        .margin(QR_MARGIN)
        .js_compatible(true)
        // H 级：收款码对污损的容忍度比登录 token 重要得多。
        .qr_options(QROptions::new().with_error_correction_level(ErrorCorrectionLevel::H))
        .dots_options(DotsOptions::new(DotType::Rounded).with_color(QR_DARK))
        .corners_square_options(
            CornersSquareOptions::new(CornerSquareType::ExtraRounded).with_color(QR_DARK),
        )
        .corners_dot_options(CornersDotOptions::new(CornerDotType::Dot).with_color(QR_DARK))
        .background_options(BackgroundOptions::new(Color::WHITE))
        .build()
        .ok()
}

/// 用 resvg 把矢量源光栅化成 premultiplied RGBA 纹理（与 ui::components::qr 同一条管线）。
fn rasterize_svg(svg: &str, target: u32) -> Option<egui::ColorImage> {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).ok()?;
    let size = tree.size();
    let side = size.width().max(size.height()).max(1.0);
    let scale = target as f32 / side;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(target, target)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Some(egui::ColorImage::from_rgba_premultiplied(
        [target as usize, target as usize],
        pixmap.data(),
    ))
}

#[cfg(test)]
mod tests {
    use super::{
        panel_height, qr_payload, ring_cell_width, ring_glyphs, ring_repeat_count, RingPath,
        ABOUT_GAP, PANEL_PADDING_BOTTOM, PANEL_PADDING_TOP, PANEL_PADDING_X, PANEL_WIDTH,
        RING_INSET, RING_RADIUS, STAGE_HEIGHT, STAGE_WIDTH,
    };

    /// 面板几何：宽 = 舞台 + 左右内边距；高 = 上内边距 + 舞台 + 说明间距 + 说明行高 + 下内边距。
    #[test]
    fn panel_geometry_matches_web() {
        assert!((STAGE_WIDTH - 308.0).abs() < 0.01);
        assert!((PANEL_WIDTH - (STAGE_WIDTH + PANEL_PADDING_X * 2.0)).abs() < 0.01);
        // 一行说明（20pt 行高）时：40 + 356 + 16 + 20 + 20 = 452。
        assert!((panel_height(20.0) - 452.0).abs() < 0.01);
        // 说明换成两行，面板只长说明那一行的高度，其余边距不变。
        let two_lines = panel_height(40.0);
        assert!((two_lines - 472.0).abs() < 0.01);
        assert!((two_lines - panel_height(20.0) - 20.0).abs() < 0.01);
        let expected = PANEL_PADDING_TOP + STAGE_HEIGHT + ABOUT_GAP + 20.0 + PANEL_PADDING_BOTTOM;
        assert!((panel_height(20.0) - expected).abs() < 0.01);
    }

    /// 收款二维码内容是 ton://transfer/<address>，不是裸地址。
    #[test]
    fn qr_payload_uses_transfer_link() {
        assert_eq!(qr_payload("UQAbc"), "ton://transfer/UQAbc");
        assert_eq!(qr_payload("  UQAbc  "), "ton://transfer/UQAbc");
        assert_eq!(qr_payload("   "), "");
    }

    /// 48 字符地址在 308x356 的舞台上：共 48 x repeats 个字形，比例严格递增且落在 0..1。
    #[test]
    fn ring_lays_out_every_character_once_per_pass() {
        let address = "EQAbCdEfGhIjKlMnOpQrStUvWxYz0123456789abcdefghij";
        assert_eq!(address.chars().count(), 48);
        let path = RingPath::new(STAGE_WIDTH, STAGE_HEIGHT, RING_RADIUS, RING_INSET);
        let repeats = ring_repeat_count(path.length(), address);
        assert!((1..=4).contains(&repeats));
        let glyphs = ring_glyphs(address, repeats);
        assert_eq!(glyphs.len(), 48 * repeats);
        let mut last = -1.0_f32;
        for glyph in &glyphs {
            assert!((0.0..1.0).contains(&glyph.fraction));
            assert!(glyph.fraction > last, "字形比例必须沿周长递增");
            last = glyph.fraction;
        }
        // 末组末尾的分隔格把最后半个格留空：最后一个字形离 1.0 还有一段距离。
        assert!(last < 0.999);
    }

    /// 格宽 = 周长 / 总字重（组数 x (4 + 分隔权重) 再乘遍数）。
    #[test]
    fn ring_cell_width_matches_total_weight() {
        let address = "EQAbCdEfGhIjKlMnOpQrStUvWxYz0123456789abcdefghij";
        let path = RingPath::new(STAGE_WIDTH, STAGE_HEIGHT, RING_RADIUS, RING_INSET);
        let repeats = ring_repeat_count(path.length(), address);
        let cell = ring_cell_width(path.length(), address, repeats);
        let expected = path.length() / (repeats as f32 * (48.0 + 12.0 * 1.5));
        assert!((cell - expected).abs() < 0.001);
        assert!(cell > 0.0);
    }

    /// 路径上的点必须落在内缩后的圆角矩形外框上，且起点在顶边中点、走一圈回到原点。
    #[test]
    fn ring_path_stays_inside_stage() {
        let path = RingPath::new(STAGE_WIDTH, STAGE_HEIGHT, RING_RADIUS, RING_INSET);
        let start = path.evaluate(0.0);
        assert!((start.pos.x - STAGE_WIDTH * 0.5).abs() < 0.01);
        assert!((start.pos.y - RING_INSET).abs() < 0.01);
        assert!(start.angle.abs() < 0.0001);
        let end = path.evaluate(path.length());
        assert!((end.pos.x - start.pos.x).abs() < 0.01);
        assert!((end.pos.y - start.pos.y).abs() < 0.01);
        let mut distance = 0.0_f32;
        while distance < path.length() {
            let pose = path.evaluate(distance);
            assert!(pose.pos.x >= RING_INSET - 0.01);
            assert!(pose.pos.x <= STAGE_WIDTH - RING_INSET + 0.01);
            assert!(pose.pos.y >= RING_INSET - 0.01);
            assert!(pose.pos.y <= STAGE_HEIGHT - RING_INSET + 0.01);
            distance += 7.0;
        }
    }
}
