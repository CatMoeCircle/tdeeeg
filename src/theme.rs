//! 主题与字体
//!
//! 视觉规则：
//! - 默认浅色（白底）；未开亚克力时就是不透明白色。
//! - Windows 10+ 开亚克力后，面板底色带 alpha，模糊由窗口合成器提供。
//! - 字体用 fontdb 枚举系统字体，不硬编码路径。

use std::sync::{Arc, OnceLock};

use crate::paint::Rgb;
use eframe::egui::{Color32, Context, FontData, FontDefinitions, FontFamily, Style, Visuals};

// 孤儿规则允许：Rgb 是本地类型，Color32 是外部类型。
impl From<Rgb> for Color32 {
    fn from(rgb: Rgb) -> Self {
        Color32::from_rgb(rgb.r, rgb.g, rgb.b)
    }
}
use fontdb::{Database, Family, Query, Weight};

// ── 主题色（accent）────────────────────────────────────────
// 主题色是 CSS 变量（--app-brand），默认 #2aabee，设置里可换 12 个预设或自定义。
// 这里用一个原子量存 RGB，所有自绘控件只通过 brand() 取色，换色后下一帧全局生效。
static ACCENT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x2a_ab_ee);

/// web 默认主题色（ThemeSettings.vue 预设第一项）。
pub const DEFAULT_ACCENT: Color32 = Color32::from_rgb(0x2a, 0xab, 0xee);
/// 设置状态层用的无框架版本（默认主题色 #2aabee）。
pub const DEFAULT_ACCENT_RGB: Rgb = Rgb::from_rgb(0x2a, 0xab, 0xee);

// ── 语义色（成功 / 警告 / 危险）──────────────────────────────
// 设置 → 外观 → 主题 → 语义色 可覆盖；留空回落到下面这三个默认值。
// 与主题色一样存原子量：改色后所有自绘控件下一帧就跟着变，不用重启。
pub const SUCCESS_RGB: Rgb = Rgb::from_rgb(0x2b, 0xa4, 0x71);
pub const WARNING_RGB: Rgb = Rgb::from_rgb(0xe3, 0x73, 0x18);
pub const ERROR_RGB: Rgb = Rgb::from_rgb(0xd5, 0x49, 0x41);

static SEMANTIC_SUCCESS: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(0x2b_a4_71);
static SEMANTIC_WARNING: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(0xe3_73_18);
static SEMANTIC_ERROR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0xd5_49_41);

/// 设置语义色（外观 → 主题 → 语义色）；调用点见 App::apply_settings。
pub fn set_semantic(success: Rgb, warning: Rgb, error: Rgb) {
    use std::sync::atomic::Ordering::Relaxed;
    SEMANTIC_SUCCESS.store(pack(Color32::from(success)), Relaxed);
    SEMANTIC_WARNING.store(pack(Color32::from(warning)), Relaxed);
    SEMANTIC_ERROR.store(pack(Color32::from(error)), Relaxed);
}

/// 成功色（默认 #2ba471）。
pub fn success() -> Color32 {
    unpack(SEMANTIC_SUCCESS.load(std::sync::atomic::Ordering::Relaxed))
}

/// 警告色（默认 #e37318）。
pub fn warning() -> Color32 {
    unpack(SEMANTIC_WARNING.load(std::sync::atomic::Ordering::Relaxed))
}

/// 危险色（默认 #d54941）。
pub fn error() -> Color32 {
    unpack(SEMANTIC_ERROR.load(std::sync::atomic::Ordering::Relaxed))
}

// ── 主题模式（浅色 / 深色）──────────────────────────────────
// 颜色统一走下面的函数而不是 const：切换深色只需要改一个原子量，
// 所有自绘控件（列表、设置页、气泡）下一帧就跟着变。
static DARK_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_dark(dark: bool) {
    DARK_MODE.store(dark, std::sync::atomic::Ordering::Relaxed);
}

pub fn is_dark() -> bool {
    DARK_MODE.load(std::sync::atomic::Ordering::Relaxed)
}

fn pack(color: Color32) -> u32 {
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}

fn unpack(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// 设置主题色（存原值；深浅两套共用，深色模式按对比度自动提亮）。
pub fn set_accent(color: Rgb) {
    ACCENT.store(
        pack(Color32::from(color)),
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// 设置里保存的主题色原值。
pub fn accent() -> Color32 {
    unpack(ACCENT.load(std::sync::atomic::Ordering::Relaxed))
}

/// 实际使用的品牌色：深色底上过暗的主题色会被吃掉，按对比度往白里混；
/// 浅色底上过亮（比如接近纯白）则往黑里压一点，保证按钮/选中描边看得见。
pub fn brand() -> Color32 {
    let base = accent();
    let lum = luminance(base);
    if is_dark() {
        if lum < 0.42 {
            blend(base, Color32::WHITE, ((0.42 - lum) / 0.58 * 0.85).min(0.85))
        } else {
            base
        }
    } else if lum > 0.74 {
        blend(base, Color32::BLACK, ((lum - 0.74) / 0.26 * 0.55).min(0.55))
    } else {
        base
    }
}

/// 品牌色浅底（选中行、分段控件、开关底）：主题色混页面底。
pub fn brand_soft() -> Color32 {
    if is_dark() {
        blend(window_bg(), brand(), 0.24)
    } else {
        blend(window_bg(), brand(), 0.13)
    }
}

/// 比 brand_soft 更淡一档（大块预览卡的选中底）。
pub fn brand_softer() -> Color32 {
    if is_dark() {
        blend(window_bg(), brand(), 0.14)
    } else {
        blend(window_bg(), brand(), 0.07)
    }
}

/// 给任意底色挑文字色（浅底用深字、深底用白字），主题色预设里也会用到。
pub fn contrast_text(color: Color32) -> Color32 {
    if luminance(color) > 0.62 {
        Color32::from_rgb(0x11, 0x18, 0x27)
    } else {
        Color32::WHITE
    }
}

/// 压在品牌色上的文字/图标颜色。
pub fn on_brand() -> Color32 {
    contrast_text(brand())
}

fn luminance(color: Color32) -> f32 {
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) / 255.0
}

/// 线性插值：t=0 → a，t=1 → b。用来做「主题色 × 页面底」的浅色底。
pub fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let [ar, ag, ab, _] = a.to_srgba_unmultiplied();
    let [br, bg, bb, _] = b.to_srgba_unmultiplied();
    let mix = |x: u8, y: u8| {
        (x as f32 * (1.0 - t) + y as f32 * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgb(mix(ar, br), mix(ag, bg), mix(ab, bb))
}

fn pick(light: Color32, dark: Color32) -> Color32 {
    if is_dark() {
        dark
    } else {
        light
    }
}

// ── 页面底色（主题二级页的「背景色」）──────────────────────
// 0 表示「默认」；设置后只在没开亚克力时可见（亚克力下透出系统材质）。
static PAGE_BG_LIGHT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static PAGE_BG_DARK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// 设置页面底色（浅色 / 深色两套）；传 None 表示该模式恢复默认。
pub fn set_page_bg(light: Option<Rgb>, dark: Option<Rgb>) {
    PAGE_BG_LIGHT.store(
        light.map(|c| pack(Color32::from(c))).unwrap_or(0),
        std::sync::atomic::Ordering::Relaxed,
    );
    PAGE_BG_DARK.store(
        dark.map(|c| pack(Color32::from(c))).unwrap_or(0),
        std::sync::atomic::Ordering::Relaxed,
    );
}

fn page_bg_light() -> Color32 {
    match PAGE_BG_LIGHT.load(std::sync::atomic::Ordering::Relaxed) {
        0 => Color32::from_rgb(0xf5, 0xf5, 0xf5),
        v => unpack(v),
    }
}

fn page_bg_dark() -> Color32 {
    match PAGE_BG_DARK.load(std::sync::atomic::Ordering::Relaxed) {
        0 => Color32::from_rgb(0x1e, 0x29, 0x3b),
        v => unpack(v),
    }
}

/// 主背景（无亚克力时的兜底）
pub fn window_bg() -> Color32 {
    pick(page_bg_light(), page_bg_dark())
}

/// 媒体查看器（图片 / 视频）的舞台底色。
///
/// 半透明压暗：舞台底透出底下的聊天界面，同时把画面衬出来；深浅主题同一档。
/// 半透明时 DWM 边框无法跟随透明度，`window::set_viewer_border` 会改为不染色。
pub fn viewer_backdrop() -> Color32 {
    Color32::from_black_alpha(160)
}

/// Android 媒体查看器全屏模式的不透明底色：隐藏顶部栏后，底下的页面 / 标题栏不再透出来。
pub fn viewer_backdrop_solid() -> Color32 {
    Color32::from_rgb(0x0b, 0x0d, 0x10)
}

/// 整屏压暗遮罩（资料页钱包大卡等浮层）：纯黑 ~50%，深浅主题同一档。
///
/// 和 [viewer_backdrop] 分开定义：两者用途不同，透明度要各自调整。
pub fn scrim() -> Color32 {
    Color32::from_black_alpha(128)
}

/// 开屏退场圆形遮罩的底色。
///
/// 云母模式下窗口本身是透明的（云母由 DWM 画），egui 侧拿不到真实颜色，只能用近似值；
/// 非云母材质直接用窗口底色，否则遮罩边缘会和窗口底色对不上。
pub fn curtain_bg(mica: bool) -> Color32 {
    if mica {
        pick(
            Color32::from_rgb(0xee, 0xf3, 0xf8),
            Color32::from_rgb(0x1a, 0x22, 0x27),
        )
    } else {
        window_bg()
    }
}

/// 侧边栏背景：页面上再压暗 3%，保留一点层次又不喧宾夺主。
pub fn sidebar_bg() -> Color32 {
    blend(window_bg(), Color32::BLACK, 0.03)
}

pub fn card_bg() -> Color32 {
    pick(
        Color32::from_rgb(0xff, 0xff, 0xff),
        Color32::from_rgb(0x24, 0x24, 0x24),
    )
}

/// 悬浮资料小卡片（消息头像右击）的底色。
///
/// 浅色 rgba(255,255,255,.82)、
/// 深色 rgba(34,34,34,.82)，配合 backdrop blur 使用；拿不到毛玻璃时也作为近似兜底。
pub fn popover_bg() -> Color32 {
    pick(
        Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 0xd1),
        Color32::from_rgba_unmultiplied(0x22, 0x22, 0x22, 0xd1),
    )
}

/// 悬浮卡片的 1pt 描边。
pub fn popover_border() -> Color32 {
    pick(
        Color32::from_rgba_unmultiplied(0, 0, 0, 26),
        Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 26),
    )
}

/// 悬浮卡片投影（0 20px 45px rgba(0,0,0,.18)）。
pub fn popover_shadow() -> eframe::egui::epaint::Shadow {
    eframe::egui::epaint::Shadow {
        offset: [0, 20],
        blur: 45,
        spread: 0,
        color: Color32::from_black_alpha(46),
    }
}

/// 品牌色悬停态：浅色压暗、深色提亮一档。
pub fn brand_hover() -> Color32 {
    if is_dark() {
        blend(brand(), Color32::WHITE, 0.12)
    } else {
        blend(brand(), Color32::BLACK, 0.12)
    }
}

/// 次级按钮底（.csc-btn：black/5，深色 white/8）。
pub fn secondary_button_bg() -> Color32 {
    pick(
        Color32::from_rgba_unmultiplied(0, 0, 0, 13),
        Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 20),
    )
}

/// 次级按钮悬停底（black/9，深色 white/14）。
pub fn secondary_button_hover() -> Color32 {
    pick(
        Color32::from_rgba_unmultiplied(0, 0, 0, 23),
        Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 36),
    )
}

/// 服务消息 / 日期分隔胶囊的底色（.msg-notice-surface：白 40% / 黑 20% + 12px 模糊）。
pub fn notice_surface() -> Color32 {
    // 半透明覆盖层：浅色 = 黑 8%（白底上才有形状），深色 = 白 8%。
    // 浅色使用黑 8%：在白色内容卡上仍有可见轮廓。
    if is_dark() {
        Color32::from_rgba_unmultiplied(255, 255, 255, 20)
    } else {
        Color32::from_rgba_unmultiplied(0, 0, 0, 20)
    }
}

/// 输入胶囊底色（bg-white/70 dark:bg-gray-800/70 + backdrop-blur）。
pub fn composer_surface() -> Color32 {
    if is_dark() {
        Color32::from_rgba_unmultiplied(0x2c, 0x2c, 0x2c, 178)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, 178)
    }
}

/// 消息页顶部标题栏 / 置顶栏 / 底部输入条的玻璃面。
///
/// 浅色用近白的 92.5% 白（`rgba(255,255,255,236)`）：卡片下方有 `glass_shadow`，
/// 旧的 70% 白会让阴影从半透明底里透出来，整条看起来发灰；提白后阴影只在边缘留下层次。
/// 深色保持原来的 70% 深灰，不改变暗色观感。
pub fn message_glass_surface() -> Color32 {
    message_glass_surface_for(is_dark())
}

fn message_glass_surface_for(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgba_unmultiplied(0x2c, 0x2c, 0x2c, 178)
    } else {
        Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 236)
    }
}

/// 消息页顶部磨砂玻璃带的白色雾化 tint（随纵向 coverage 一起淡出）。
///
/// 纯模糊叠在白色聊天底上几乎看不出来；浅色加一层半透明白，让顶部带和标题胶囊
/// 呈现可见的「白磨砂」玻璃。深色保持透明 tint（纯模糊），不改暗色观感。
pub fn message_top_glass_tint() -> Color32 {
    message_top_glass_tint_for(is_dark())
}

fn message_top_glass_tint_for(dark: bool) -> Color32 {
    if dark {
        Color32::TRANSPARENT
    } else {
        Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 128)
    }
}

// ── 自己消息气泡内的文字色覆盖 ────────────────────────────────
//
// 自己消息固定用 #E3FEE0 绿底 + text-gray-900 深色文字（
// selfBubbleStyle，明暗主题一致）。egui 的颜色都走本模块，绘制绿色气泡期间用
// `with_self_bubble_text` 临时把主/次/淡三种文字色切到 灰阶，出作用域还原。
thread_local! {
    static SELF_BUBBLE_TEXT: std::cell::Cell<bool> = std::cell::Cell::new(false);
}

/// 在绿底自己气泡内执行绘制：期间文字色取 gray-900/gray-500/gray-400。
pub fn with_self_bubble_text<R>(f: impl FnOnce() -> R) -> R {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            SELF_BUBBLE_TEXT.with(|flag| flag.set(self.0));
        }
    }
    let previous = SELF_BUBBLE_TEXT.with(|flag| flag.replace(true));
    let _reset = Reset(previous);
    f()
}

fn self_bubble_text_active() -> bool {
    SELF_BUBBLE_TEXT.with(std::cell::Cell::get)
}

pub fn text_primary() -> Color32 {
    if self_bubble_text_active() {
        // 自己绿气泡内 text-gray-900。
        return Color32::from_rgb(0x11, 0x18, 0x27);
    }
    pick(
        Color32::from_rgb(0x1c, 0x1c, 0x1c),
        Color32::from_rgb(0xe7, 0xeb, 0xf0),
    )
}

pub fn text_muted() -> Color32 {
    if self_bubble_text_active() {
        // 自己绿气泡内 text-gray-500。
        return Color32::from_rgb(0x6b, 0x72, 0x80);
    }
    pick(
        Color32::from_rgb(0x64, 0x64, 0x64),
        Color32::from_rgb(0xa8, 0xb2, 0xc0),
    )
}

pub fn text_faint() -> Color32 {
    if self_bubble_text_active() {
        // 自己绿气泡内 text-gray-400。
        return Color32::from_rgb(0x9c, 0xa3, 0xaf);
    }
    pick(
        Color32::from_rgb(0x9a, 0x9a, 0x9a),
        Color32::from_rgb(0x87, 0x92, 0xa4),
    )
}

// ── 消息卡片成员标签 ──────────────────────────────────────────
//
// 成员标签画在消息头右侧：群主 #6560F6、管理员 #75C873，
// 胶囊底色是同一 RGB 的 15% 透明度，文字取深一档的派生色（HSV 饱和度 +0.05、亮度 -0.1）。
// 普通成员没有胶囊，文字用 MessageSubtleLabelBrush（浅色 / 深色各一档）。

/// 群主标签主色（明暗主题相同）。
pub fn member_tag_owner() -> Color32 {
    Color32::from_rgb(0x65, 0x60, 0xf6)
}

/// 群主标签的 15% 透明胶囊底色。
pub fn member_tag_owner_bg() -> Color32 {
    with_alpha(member_tag_owner(), 0.15)
}

/// 群主标签文字色（#504BDD）。
pub fn member_tag_owner_text() -> Color32 {
    Color32::from_rgb(0x50, 0x4b, 0xdd)
}

/// 管理员标签主色（明暗主题相同）。
pub fn member_tag_admin() -> Color32 {
    Color32::from_rgb(0x75, 0xc8, 0x73)
}

/// 管理员标签的 15% 透明胶囊底色。
pub fn member_tag_admin_bg() -> Color32 {
    with_alpha(member_tag_admin(), 0.15)
}

/// 管理员标签文字色（#5EAF5C）。
pub fn member_tag_admin_text() -> Color32 {
    Color32::from_rgb(0x5e, 0xaf, 0x5c)
}

/// 普通成员的自定义成员标签文字色（浅色 / 深色各一档）。
pub fn member_tag_member() -> Color32 {
    pick(
        Color32::from_rgb(0xa1, 0xad, 0xb6),
        Color32::from_rgb(0x6d, 0x7f, 0x8f),
    )
}

/// 给任意主题色叠加透明度（`opacity` 0..=1，四舍五入到 0..=255）。
pub(crate) fn with_alpha(color: Color32, opacity: f32) -> Color32 {
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(r, g, b, alpha)
}

/// 消息里的「链接蓝」：话题标签 / 提及 / 命令 / URL / 引用块竖条 / 引号共用。
///
/// **不跟主题色走**。把这些实体固定成 `text-blue-500`（深色 `text-blue-400`），
/// 色值固定为 `#168ACD`。用 [`brand`] 的话
/// 用户换主题色（绿 / 紫 / 橙）会把消息正文里的标签一起染色，引用块竖条、右上角
/// 引号又各自取色，同一条消息里会出现三个「强调色」。
/// 深色底按 35% 往白里混，保证在深气泡上仍然读得清。
pub fn link() -> Color32 {
    pick(
        Color32::from_rgb(0x16, 0x8a, 0xcd),
        blend(Color32::from_rgb(0x16, 0x8a, 0xcd), Color32::WHITE, 0.35),
    )
}

/// 引用块底色（`#E6F4FB`，≈ 卡片底混 10% 链接蓝）。
///
/// 引用块靠「淡底 + 左侧竖条 + 右上角引号」三件套和正文区分，正文颜色不改
/// （引用块里的字仍取正文色，不额外压成 gray-600）。
pub fn quote_fill() -> Color32 {
    if is_dark() {
        blend(card_bg(), link(), 0.16)
    } else {
        blend(card_bg(), link(), 0.10)
    }
}

/// 引用块左侧竖条 / 右上角引号的颜色（与链接蓝同色）。
pub fn quote_bar() -> Color32 {
    link()
}

/// 引用块正文色：不改字色，直接取正文色。
pub fn quote_text() -> Color32 {
    text_primary()
}

/// 自己绿气泡里的时间 / 观看数 / 对勾。
///
/// 自己发的绿色气泡上不用灰阶，而是绿系的浅绿
/// （≈ `#6DC264`，气泡底 `#E3FEE0`，明暗主题一致）。
pub fn bubble_meta_self() -> Color32 {
    Color32::from_rgb(0x6d, 0xc2, 0x64)
}

pub fn pane_divider() -> Color32 {
    pick(
        Color32::from_rgb(0xdc, 0xdc, 0xdc),
        Color32::from_rgb(0x5e, 0x5e, 0x5e),
    )
}

pub fn divider() -> Color32 {
    pick(
        Color32::from_rgb(0xe7, 0xe7, 0xe7),
        Color32::from_rgb(0x39, 0x39, 0x39),
    )
}

/// 富文本表格的网格线颜色。
///
/// **不能复用 [`divider`]**：表格线要画在表头格的底色上，而表头底色是
/// [`table_header_fill`]，浅色下算出来正好是 `(232,232,232)`、
/// 深色下 `(56,56,56)`——和 `divider()` 只差 1 个色阶，交界处等于隐形。
/// 这里按「比表头底色再压一档」给，确保压在表头底 / 隔行底 / 普通格上都看得见。
pub fn table_grid() -> Color32 {
    let base = table_header_fill();
    // 浅色再深 12%、深色再亮 20%：两个方向都是「和底色拉开一档」的中性灰。
    if is_dark() {
        blend(base, text_primary(), 0.20)
    } else {
        blend(base, text_primary(), 0.12)
    }
}

/// 富文本表格的表头 / 隔行底色。
///
/// 实际 浅色下是 `(249,249,249)`、正文气泡底 `(255,255,255)`：约 2.4% 的黑
/// 不是把正文色按 10% 压上去那种明显灰块。深色下是 6% 的白。
pub fn table_header_fill() -> Color32 {
    if is_dark() {
        blend(card_bg(), Color32::WHITE, 0.06)
    } else {
        blend(card_bg(), Color32::BLACK, 0.024)
    }
}

pub fn hover_bg() -> Color32 {
    pick(
        Color32::from_rgb(0xe8, 0xe8, 0xe8),
        Color32::from_rgb(0x2a, 0x35, 0x45),
    )
}

/// 选中行底色：`bg-blue-50/70` —— 主题色混页面底，换主题色跟着变。
pub fn selected_bg() -> Color32 {
    brand_soft()
}

/// 消息正文的文本选区底色：主题色半透明，压在字形上仍能看清正文。
pub fn text_selection_bg() -> Color32 {
    let brand = brand();
    Color32::from_rgba_unmultiplied(
        brand.r(),
        brand.g(),
        brand.b(),
        if is_dark() { 0x66 } else { 0x55 },
    )
}

// ── 会话列表（配色）──────────────
// 注意：这三个必须是 unmultiplied。用 from_rgba_premultiplied(0xff,0xff,0xff,0xb3)
// 这种「通道值 > alpha」的颜色，混合时会算成 255 + 底*(1-a)，在壁纸上直接爆成纯白
// （分组栏胶囊的边框、行 hover/选中的白底都会变成一整块白）。
pub fn list_hover() -> Color32 {
    pick(
        Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 0xb3),
        Color32::from_rgba_unmultiplied(0x30, 0x34, 0x3a, 0xb3),
    )
}

pub fn list_selected() -> Color32 {
    pick(
        Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 0xcc),
        Color32::from_rgba_unmultiplied(0x30, 0x34, 0x3a, 0xcc),
    )
}

pub fn list_selected_border() -> Color32 {
    pick(
        Color32::from_rgba_unmultiplied(0x80, 0x80, 0x80, 0x33),
        Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 0x1f),
    )
}

/// 搜索框 / 分组栏的玻璃面
pub fn glass_surface() -> Color32 {
    // 用 unmultiplied：premultiplied 传白色 RGB 等于“不透明白”，
    // 搜索框/分组栏就永远透不出后面的内容，磨砂玻璃效果无从谈起
    pick(
        Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 0xee),
        Color32::from_rgba_unmultiplied(0x24, 0x28, 0x2e, 0xee),
    )
}

pub fn glass_surface_active() -> Color32 {
    pick(
        Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 0xe6),
        Color32::from_rgba_unmultiplied(0x34, 0x39, 0x40, 0xe6),
    )
}

/// 分组栏 / 分类栏 soft 样式的选中胶囊底（浅色 `bg-blue-50`、深色 `bg-blue-500/20`）。
///
/// 走主题色的浅底档位 [`brand_soft`]（与选中行同一档）：换主题色胶囊跟着变，不再写死蓝色。
/// 这一档比 [`brand_softer`] 深一级：压在白色玻璃面上也不会糊成一片。
pub fn folder_soft_indicator() -> Color32 {
    brand_soft()
}

/// `UI_GLASS_SURFACE` 的双层投影：0 1px 2px rgba(0,0,0,.06) + 0 2px 6px -1px rgba(0,0,0,.10)。
///
/// 搜索框、分组胶囊、玻璃卡片都用它；egui 的 `Shadow` 只能表达一层，
/// 所以这里返回两层，由 `widgets::glass_shadow` 依次画上去。
pub fn glass_shadow_layers() -> [eframe::egui::epaint::Shadow; 2] {
    let a = if is_dark() { 120 } else { 16 };
    let b = if is_dark() { 140 } else { 26 };
    [
        eframe::egui::epaint::Shadow {
            offset: [0, 1],
            blur: 2,
            spread: 0,
            color: Color32::from_black_alpha(a),
        },
        eframe::egui::epaint::Shadow {
            offset: [0, 2],
            blur: 6,
            spread: 0,
            color: Color32::from_black_alpha(b),
        },
    ]
}

pub fn detail_bg() -> Color32 {
    pick(
        Color32::from_rgb(0xff, 0xff, 0xff),
        Color32::from_rgb(0x24, 0x24, 0x24),
    )
}

pub fn settings_bg() -> Color32 {
    pick(
        Color32::from_rgb(0xf5, 0xf5, 0xf5),
        Color32::from_rgb(0x1e, 0x29, 0x3b),
    )
}

/// 单层投影：egui 的 `Frame::shadow` 只接受一个 Shadow。
pub fn glass_shadow() -> eframe::egui::epaint::Shadow {
    glass_shadow_layers()[1]
}

/// 分段控件的底槽：浅色是浅灰，深色要压成比卡片更暗的槽，
/// 否则深色模式下会出现一条亮灰底、未选中文字几乎看不见。
/// 弹窗里的灰底横幅：动画插图的底条。
pub fn banner_bg() -> Color32 {
    pick(
        Color32::from_rgb(0xf3, 0xf4, 0xf6),
        Color32::from_rgba_unmultiplied(0x1f, 0x29, 0x37, 0xcc),
    )
}

/// 警告色浅底（琥珀）：清单弹窗顶部「非 Premium」提示条的
/// `bg-amber-50 dark:bg-amber-400/10`。
///
/// 由 [WARNING] 按比例混进卡片底色得到，切主题 / 换强调色都跟着走，
/// 不要在页面里写死 `#fef3c7` 这类常量（§6.1）。
pub fn warning_soft() -> Color32 {
    blend(card_bg(), warning(), if is_dark() { 0.14 } else { 0.10 })
}

pub fn segmented_track() -> Color32 {
    pick(
        Color32::from_rgba_premultiplied(0x80, 0x80, 0x80, 0x24),
        Color32::from_rgba_premultiplied(0x00, 0x00, 0x00, 0x5c),
    )
}

// ── 设置页 Slider（Liquid Glass 胶囊滑块）──────────────────────
//
// 规格：轨道 7pt 高、完整胶囊圆角；未激活浅灰、激活取主题色 brand()；
// 白色玻璃圆形滑块 + 主题色描边 + 柔和阴影；拖动时上方浮出数值气泡。
// 深色模式单独压暗轨道 / 气泡底色，描边与气泡文字仍用提亮后的 brand()。

/// Slider 未激活轨道底色（浅色 #E7E8EA；深色压成中灰，避免在卡片上过亮）。
pub fn slider_track() -> Color32 {
    pick(
        Color32::from_rgb(0xe7, 0xe8, 0xea),
        Color32::from_rgb(0x3b, 0x40, 0x48),
    )
}

/// Slider 未激活轨道在 hover / pressed 时的底色，比静止态略深一档。
pub fn slider_track_hover() -> Color32 {
    pick(
        Color32::from_rgb(0xdc, 0xde, 0xe2),
        Color32::from_rgb(0x47, 0x4d, 0x57),
    )
}

/// Slider 档位刻度（未选中、档位不密集时）。
pub fn slider_tick() -> Color32 {
    pick(
        Color32::from_rgb(0xc6, 0xc9, 0xcf),
        Color32::from_rgb(0x5c, 0x62, 0x6d),
    )
}

/// Slider 档位较多、自动抽稀时的未选中刻度（更淡，减少拥挤感）。
pub fn slider_tick_faint() -> Color32 {
    pick(
        Color32::from_rgb(0xd5, 0xd8, 0xdd),
        Color32::from_rgb(0x4a, 0x50, 0x59),
    )
}

/// Slider 激活轨道底色：`emphasis` 0 = 静止 brand()，1 = hover 提亮后的 brand_hover()。
pub fn slider_fill(emphasis: f32) -> Color32 {
    blend(brand(), brand_hover(), emphasis.clamp(0.0, 1.0))
}

/// Slider 激活轨道顶部的玻璃高光（白色半透明，随 emphasis 增强）。
pub fn slider_gloss(emphasis: f32) -> Color32 {
    let a = (if is_dark() { 26.0 } else { 30.0 } + 24.0 * emphasis.clamp(0.0, 1.0)) as u8;
    Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, a)
}

/// Slider 圆形玻璃滑块顶部高光色。
pub fn slider_thumb_high() -> Color32 {
    pick(
        Color32::from_rgb(0xff, 0xff, 0xff),
        Color32::from_rgb(0xf5, 0xf8, 0xfc),
    )
}

/// Slider 圆形玻璃滑块底部内层渐变（掺入一点主题色的白）。
pub fn slider_thumb_low() -> Color32 {
    blend(Color32::WHITE, brand(), if is_dark() { 0.22 } else { 0.10 })
}

/// Slider 圆形滑块的主题色描边（浅色 / 深色都保证在白底和深底上有清晰边界）。
pub fn slider_thumb_border() -> Color32 {
    blend(Color32::WHITE, brand(), if is_dark() { 0.58 } else { 0.66 })
}

/// Slider 滑块内侧顶部高光弧：白色半透明。
pub fn slider_thumb_highlight() -> Color32 {
    Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, if is_dark() { 110 } else { 170 })
}

/// Slider 滑块下方的主题色光晕（仅 hover / pressed 时明显）。
pub fn slider_thumb_glow(emphasis: f32) -> Color32 {
    let [r, g, b, _] = brand().to_srgba_unmultiplied();
    let a = (emphasis.clamp(0.0, 1.0) * if is_dark() { 64.0 } else { 46.0 }) as u8;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// Slider 滑块柔和投影：浅色下很淡（避免黑色硬投影），hover / pressed 时加深一档。
pub fn slider_thumb_shadow(emphasis: f32) -> eframe::egui::epaint::Shadow {
    let e = emphasis.clamp(0.0, 1.0);
    let offset_y = 1 + (e * 2.0).round() as i8;
    let blur = 5 + (e * 4.0).round() as u8;
    let alpha =
        (if is_dark() { 96.0 } else { 26.0 } + e * if is_dark() { 44.0 } else { 22.0 }) as u8;
    eframe::egui::epaint::Shadow {
        offset: [0, offset_y],
        blur,
        spread: 0,
        color: Color32::from_black_alpha(alpha),
    }
}

/// Slider 数值气泡底色（浅色近白、深色深灰，都带一点透明度）。
pub fn slider_bubble_bg() -> Color32 {
    pick(
        Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 0xf6),
        Color32::from_rgba_unmultiplied(0x2b, 0x31, 0x3a, 0xf7),
    )
}

/// Slider 数值气泡的 1pt 描边（略掺主题色）。
pub fn slider_bubble_border() -> Color32 {
    if is_dark() {
        blend(Color32::from_rgb(0x2b, 0x31, 0x3a), brand(), 0.45)
    } else {
        blend(Color32::WHITE, brand(), 0.26)
    }
}

/// Slider 数值气泡投影（柔和、低对比）。
pub fn slider_bubble_shadow() -> eframe::egui::epaint::Shadow {
    eframe::egui::epaint::Shadow {
        offset: [0, 3],
        blur: 10,
        spread: 0,
        color: Color32::from_black_alpha(if is_dark() { 86 } else { 32 }),
    }
}

/// 悬停/选中的小投影，对照 `--app-shadow-1: 0 0 3px rgba(0,0,0,.25)`。
pub fn hover_shadow() -> eframe::egui::epaint::Shadow {
    eframe::egui::epaint::Shadow {
        offset: [0, 0],
        blur: 3,
        spread: 0,
        color: Color32::from_black_alpha(if is_dark() { 150 } else { 55 }),
    }
}

/// 整窗毛玻璃底层。
///
/// 顶栏、侧边栏不铺自己的底色，透出的就是这一层；内容区圆角卡片的缺口、
/// 右下 4px 的缝里看到的也是它，所以整窗观感是“一张卡片浮在毛玻璃上”。
pub fn chrome_glass() -> Color32 {
    // elevated 色 28% + 系统亚克力模糊。
    // Win11 上的 `Effect::Acrylic` 只设了 DWMSBT_TRANSIENTWINDOW
    // color 参数被 window-vibrancy 忽略，所以深色的“压暗”就是这 28% 的叠加。
    pick(
        Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 0x47),
        Color32::from_rgba_unmultiplied(0x2c, 0x2c, 0x2c, 0x47),
    )
}

/// 未读角标（；主题色会重映射 Tailwind blue，所以跟着品牌色走）
pub fn badge() -> Color32 {
    brand()
}
/// 静音会话的未读角标
pub const BADGE_GRAY: Color32 = Color32::from_rgb(0x9a, 0xa6, 0xb2);
/// 在线小绿点
pub const ONLINE_GREEN: Color32 = Color32::from_rgb(0x2b, 0xc1, 0x6f);
/// 蓝 V 认证印章（浅色 #007fea / 深色 #4cb2ff）。
///
/// 印章是实心图形，深浅两档是 web 各自取的对比色；与其它语义色一样走 `pick`，
/// 切主题下一帧跟着变。
pub fn verified_blue() -> Color32 {
    pick(
        Color32::from_rgb(0x00, 0x7f, 0xea),
        Color32::from_rgb(0x4c, 0xb2, 0xff),
    )
}

/// 置顶胶囊底色
pub fn pin_pill_bg() -> Color32 {
    pick(
        Color32::from_rgba_unmultiplied(0x80, 0x80, 0x80, 0x1a),
        Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 0x14),
    )
}

pub fn pin_pill_text() -> Color32 {
    pick(
        Color32::from_rgb(0x70, 0x7b, 0x87),
        Color32::from_rgb(0xb8, 0xc0, 0xc9),
    )
}

// ── 内联键盘（消息下方的 `replyMarkupInlineKeyboard`）按钮配色 ──

/// 一个内联键盘按钮的四种颜色。
///
/// 取值来源：
/// **行内键盘（消息外）保持 Telegram 原生配色，不跟主题色**；只有富文本消息里的
/// 按钮才用 `theme=true` 的主题色版本（见 `ui::pages::message::button_chip`）。
/// 颜色放在主题层是为了跟随深浅色（默认灰按钮的底色 / 描边 / 文字、链接色的蓝）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InlineButtonPalette {
    /// 常态底色。
    pub fill: Color32,
    /// 悬停底色。
    pub hover: Color32,
    /// 1pt 描边（默认按钮是灰 60%，其它样式 `border-transparent`）。
    pub border: Color32,
    /// 文字 / 图标颜色。
    pub text: Color32,
}

/// 按 TDLib `ButtonStyle` 取内联键盘按钮配色（空串 / 未知 = 默认灰按钮）。
pub fn inline_button(style: &str) -> InlineButtonPalette {
    match style {
        // Primary / Danger / Success 都是**实心 + 白字**（不是主题色淡底）。
        "buttonStylePrimary" => InlineButtonPalette {
            fill: Color32::from_rgb(0x29, 0x8a, 0xcf),
            hover: Color32::from_rgb(0x36, 0x91, 0xd2),
            border: Color32::TRANSPARENT,
            text: Color32::WHITE,
        },
        "buttonStyleDanger" => InlineButtonPalette {
            fill: Color32::from_rgb(0xe0, 0x53, 0x56),
            hover: Color32::from_rgb(0xe2, 0x5d, 0x60),
            border: Color32::TRANSPARENT,
            text: Color32::WHITE,
        },
        "buttonStyleSuccess" => InlineButtonPalette {
            fill: Color32::from_rgb(0x61, 0xc7, 0x52),
            hover: Color32::from_rgb(0x6a, 0xca, 0x5c),
            border: Color32::TRANSPARENT,
            text: Color32::WHITE,
        },
        // 链接样式：只覆盖文字色（`text-blue-500 dark:text-blue-400`）
        // Tailwind 4 的 `border` 默认色是 currentColor，于是得到一圈同色细边。
        "buttonStyleLink" => {
            let link = pick(
                Color32::from_rgb(0x3b, 0x82, 0xf6),
                Color32::from_rgb(0x60, 0xa5, 0xfa),
            );
            InlineButtonPalette {
                fill: Color32::TRANSPARENT,
                hover: Color32::TRANSPARENT,
                border: link.gamma_multiply(0.6),
                text: link,
            }
        }
        // 默认：灰底（80%）+ 灰描边（60%）+ 深灰字；深色下是白 10% 底 + 浅灰字。
        _ => InlineButtonPalette {
            fill: pick(
                Color32::from_rgba_unmultiplied(0xf3, 0xf4, 0xf6, 0xcc),
                Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 0x1a),
            ),
            hover: pick(
                Color32::from_rgba_unmultiplied(0xe5, 0xe7, 0xeb, 0xcc),
                Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 0x26),
            ),
            border: pick(
                Color32::from_rgba_unmultiplied(0xd1, 0xd5, 0xdb, 0x99),
                Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 0x1a),
            ),
            text: pick(
                Color32::from_rgb(0x1f, 0x29, 0x37),
                Color32::from_rgb(0xf3, 0xf4, 0xf6),
            ),
        },
    }
}

/// 无头像用户的内置渐变（Telegram Web K 的 --peer-avatar-{color}-top/-bottom，
/// [顶色, 底色]，垂直渐变）：0 红 1 橙 2 紫 3 绿 4 青 5 蓝 6 粉。
/// 对应AVATAR_GRADIENTS，明暗主题共用同色板。
pub const AVATAR_GRADIENTS: [(Color32, Color32); 7] = [
    (
        Color32::from_rgb(0xff, 0x84, 0x5e),
        Color32::from_rgb(0xd4, 0x52, 0x46),
    ), // 0 红
    (
        Color32::from_rgb(0xfe, 0xbb, 0x5b),
        Color32::from_rgb(0xf6, 0x81, 0x36),
    ), // 1 橙
    (
        Color32::from_rgb(0xb6, 0x94, 0xf9),
        Color32::from_rgb(0x6c, 0x61, 0xdf),
    ), // 2 紫
    (
        Color32::from_rgb(0x9a, 0xd1, 0x64),
        Color32::from_rgb(0x46, 0xba, 0x43),
    ), // 3 绿
    (
        Color32::from_rgb(0x53, 0xed, 0xd6),
        Color32::from_rgb(0x28, 0xc9, 0xb7),
    ), // 4 青
    (
        Color32::from_rgb(0x5c, 0xaf, 0xfa),
        Color32::from_rgb(0x40, 0x8a, 0xcf),
    ), // 5 蓝
    (
        Color32::from_rgb(0xff, 0x8a, 0xac),
        Color32::from_rgb(0xd9, 0x55, 0x74),
    ), // 6 粉
];

/// 头像渐变（builtInGradient：越界一律取第 5 号蓝，取模避免调用方传任意 accent）。
pub fn avatar_gradient(index: usize) -> (Color32, Color32) {
    AVATAR_GRADIENTS[index % AVATAR_GRADIENTS.len()]
}

/// 标题 → 内置渐变下标。
pub fn avatar_color_index(title: &str) -> usize {
    let mut hash: u32 = 0;
    for ch in title.chars() {
        hash = hash.wrapping_mul(31).wrapping_add(ch as u32);
    }
    (hash % AVATAR_GRADIENTS.len() as u32) as usize
}

/// 对端强调色（发送者名 / 回复标题 / 引用图标 / 名片文字）的可读主色。
///
/// `Some(accent)` 取内置头像色板 [`AVATAR_GRADIENTS`] 的一端：浅色主题取深端（bottom），
/// 深色主题取亮端（top），越界按色板长度取模（与 [`avatar_gradient`] 同口径）。
/// `None` 回退消息链接蓝 [`link`]。与旧的名片 / 发送者规则一致，只是收敛到主题层。
pub fn peer_accent_color(accent: Option<u8>) -> Color32 {
    let Some(index) = accent else {
        return link();
    };
    peer_accent_palette_color(usize::from(index), is_dark())
}

/// 纯函数：色板下标 + 主题模式 → 可读强调色（单测可分别验证深浅两套，不碰全局主题）。
fn peer_accent_palette_color(index: usize, dark: bool) -> Color32 {
    let (top, bottom) = avatar_gradient(index);
    if dark {
        top
    } else {
        bottom
    }
}
// ── 亚克力模式（Windows 10+）────────────────────────────────
// 亚克力是 DWM 在窗口背后合成的材质：窗口自己再铺任何底色都会把模糊挡死。
// 半透明白叠上 eframe 默认的半透明深灰清屏色就几乎不透，完全看不到亚克力。
/// 主背景全透明，模糊直接交给 DWM
pub const ACRYLIC_WINDOW: Color32 = Color32::TRANSPARENT;
/// 侧边栏/会话列表也不铺底色，只用选中态、悬停态区分
pub const ACRYLIC_SIDEBAR: Color32 = Color32::TRANSPARENT;
/// 气泡/输入框保留极轻的半透明白，保证文字压在模糊背景上仍然可读
pub const ACRYLIC_CARD: Color32 = Color32::from_rgba_premultiplied(0xff, 0xff, 0xff, 0x5a);

/// 优先尝试的字体族（按观感排序，覆盖三平台常见 CJK 家族名）。
const PREFERRED_FAMILIES: [&str; 10] = [
    "Microsoft YaHei UI",
    "Microsoft YaHei",
    "PingFang SC",
    "Hiragino Sans GB",
    "Noto Sans CJK SC",
    "Noto Sans SC",
    "Source Han Sans SC",
    "WenQuanYi Micro Hei",
    "SimHei",
    "sans-serif",
];

const CJK_PROBE: char = '中';

/// 中文字体在 FontDefinitions 里的键名。
const CJK_FONT_NAME: &str = "cjk";

/// 中等字重（CSS font-weight 500）的字体族键名。
///
/// egui 0.37 没有字重概念（`FontId` 只有字号），所以「粗细」只能靠**换字体面**实现：
/// `font-weight: 500/700` 的文本，这里必须落到系统里真的 Medium/Bold 字体面上
/// 否则要么全是常规字重（发虚），要么用「同字复用叠画两次」的假粗体（边缘发糊、字宽也变）。
pub const MEDIUM_FAMILY: &str = "ui-medium";
/// 粗体（CSS font-weight 700）的字体族键名。
pub const BOLD_FAMILY: &str = "ui-bold";
/// 等宽字体的字体族键名。
pub const MONO_FAMILY: &str = "ui-mono";
/// 粗体等宽字体族的键名。
///
/// 行内代码是「等宽 + 强调字重」，egui 的 `FontId` 没有字重
/// 只能像 [`BOLD_FAMILY`] 那样落到系统里真的 Bold 等宽面上（Consolas Bold 之类）。
pub const MONO_BOLD_FAMILY: &str = "ui-mono-bold";

/// 等宽字体的候选族名（口径）。
#[cfg(not(target_os = "android"))]
const MONO_PREFERRED: [&str; 6] = [
    "Consolas",
    "SF Mono",
    "Menlo",
    "DejaVu Sans Mono",
    "Liberation Mono",
    "Courier New",
];

static FONTS: OnceLock<Arc<FontDefinitions>> = OnceLock::new();

/// 运行时主题状态：是否启用了亚克力。
#[derive(Clone, Copy, Default)]
pub struct Theme {
    pub acrylic: bool,
}

impl Theme {
    pub fn window_bg(&self) -> Color32 {
        if self.acrylic {
            if is_dark() {
                // 深色模式下 DWM 亚克力不一定会变深，铺一层半透明深色保证对比度
                Color32::from_rgba_premultiplied(0x16, 0x18, 0x1d, 0xd9)
            } else {
                ACRYLIC_WINDOW
            }
        } else {
            window_bg()
        }
    }

    pub fn sidebar_bg(&self) -> Color32 {
        if self.acrylic {
            if is_dark() {
                // 深色侧边栏同样不铺底色，直接露出系统材质
                Color32::TRANSPARENT
            } else {
                ACRYLIC_SIDEBAR
            }
        } else {
            sidebar_bg()
        }
    }

    pub fn card_bg(&self) -> Color32 {
        if self.acrylic {
            if is_dark() {
                Color32::from_rgba_premultiplied(0x00, 0x00, 0x00, 0x50)
            } else {
                ACRYLIC_CARD
            }
        } else {
            card_bg()
        }
    }

    /// 内容区圆角卡片底色。
    ///
    /// 亚克力下留一点透明，让 DWM 的模糊仍能透出来；非亚克力平台直接不透明，
    /// 保证卡片和页面底色之间还有层次。
    pub fn content_bg(&self) -> Color32 {
        if self.acrylic {
            if is_dark() {
                Color32::from_rgba_unmultiplied(0x20, 0x23, 0x28, 0xf2)
            } else {
                // 近白：太灰的话页头的玻璃（白 82%）压上去会整条发灰
                Color32::from_rgba_unmultiplied(0xfb, 0xfc, 0xfd, 0xf2)
            }
        } else {
            card_bg()
        }
    }
}

/// 建立字体表：先按族名查，查不到就做字形覆盖扫描。
pub fn install_system_font() {
    let mut fonts = FontDefinitions::default();
    // 注意不能再「挑不到中文就提前 return」：这个函数还负责注册 tgico / 符号字体 /
    // 等宽面，早退会让图标也变成豆腐块。挑不到就只用 egui 自带字体并打日志。
    #[cfg(target_os = "android")]
    install_android_platform_fonts(&mut fonts);
    #[cfg(not(target_os = "android"))]
    install_desktop_platform_fonts(&mut fonts);
    // tgico 图标字体（`assets/fonts/tgico.ttf`）：注册成独立字体族
    // 供 ui::components::tgico 按 CSS 码点图画字形（不发散到正文，避免私有区字符被误用）。
    fonts.font_data.insert(
        "tgico".to_owned(),
        Arc::new(FontData::from_static(
            crate::ui::components::tgico::font_bytes(),
        )),
    );
    fonts.families.insert(
        FontFamily::Name(crate::ui::components::tgico::FAMILY.into()),
        vec!["tgico".to_owned()],
    );
    // 按钮的类型图标
    // （`CopyFilled16` / `ArrowUpRightFilled16` / `WindowFilled16` …）是这套字体里
    // 的**实心**字形，那份 `tgico.ttf` 没有它们（同码点是别的手势/数字）。
    // 注册成独立字体族，只给 `ui::components::tgico::paint_symbol` 用，不参与正文回退。
    fonts.font_data.insert(
        "telegram-symbols".to_owned(),
        Arc::new(FontData::from_static(crate::data::font_telegram())),
    );
    fonts.families.insert(
        FontFamily::Name(crate::ui::components::tgico::SYMBOL_FAMILY.into()),
        vec!["telegram-symbols".to_owned()],
    );
    let _ = FONTS.set(Arc::new(fonts));
}

/// Android：主字体只挑一个面（mmap，不复制）；其余缺字由 `android_fonts` 的
/// `FontProvider` 按字符懒加载，启动时不再扫描 / 加载整目录字体。
#[cfg(target_os = "android")]
fn install_android_platform_fonts(fonts: &mut FontDefinitions) {
    match crate::android_fonts::pick_cjk_font(&PREFERRED_FAMILIES) {
        Some((family, data)) => {
            eprintln!("[theme] 中文字体：{family}");
            attach_cjk(fonts, data);
        }
        None => eprintln!("[theme] 没找到含中文字形的系统字体，中文会缺字"),
    }
}

/// 桌面：fontdb 枚举系统字体，挑中文主字体 / 字重面 / 等宽面 / ✦ 装饰字体。
#[cfg(not(target_os = "android"))]
fn install_desktop_platform_fonts(fonts: &mut FontDefinitions) {
    let mut db = Database::new();
    // 由 fontdb 自己决定去哪找：Windows 注册表、macOS CoreText、Linux fontconfig
    db.load_system_fonts();

    match pick_cjk_font(&db) {
        Some((family, data)) => {
            eprintln!("[theme] 中文字体：{family}");
            attach_cjk(fonts, data);
        }
        None => eprintln!(
            "[theme] 没找到含中文字形的系统字体（已扫 {} 个字体面），中文会缺字",
            db.len()
        ),
    }
    // 装饰字符 ✦（U+2726）字体族：egui 的系统 fallback 只按 script 找字，Common
    // script 的装饰符号（摘要按钮的星光）会落空成豆腐块；这里按已知字体族单独挑
    // 一个含该字形的面注册成 `sparkle` 族，摘要按钮只用它画这两颗星。
    if let Some((_, data)) = load_sparkle_face(&db) {
        fonts
            .font_data
            .insert(SPARKLE_FAMILY.to_owned(), std::sync::Arc::new(data));
        fonts.families.insert(
            FontFamily::Name(SPARKLE_FAMILY.into()),
            vec![SPARKLE_FAMILY.to_owned()],
        );
        SPARKLE_AVAILABLE.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    // 字重面：font-weight 500 / 700 只能靠换字体面表达（egui 的 FontId 没有字重）。
    // 找不到对应字重时返回 None —— 页面继续用常规字体族，不会退化成假粗体。
    for (key, weight) in [(MEDIUM_FAMILY, Weight::MEDIUM), (BOLD_FAMILY, Weight::BOLD)] {
        if let Some((_, data)) = load_weight_face(&db, weight) {
            fonts.font_data.insert(key.to_string(), Arc::new(data));
            fonts.families.insert(
                FontFamily::Name(key.into()),
                vec![key.to_string(), CJK_FONT_NAME.to_string()],
            );
        }
    }
    // 等宽面：地址 / 二维码地址带都用 `ui-monospace, …, Consolas, monospace`
    if let Some((_, data)) = load_mono_face(&db) {
        fonts
            .font_data
            .insert(MONO_FAMILY.to_string(), Arc::new(data));
        fonts.families.insert(
            FontFamily::Name(MONO_FAMILY.into()),
            vec![MONO_FAMILY.to_string(), CJK_FONT_NAME.to_string()],
        );
    }
    // // 粗体等宽面：行内代码是等宽 + 强调字重，egui 的
    // FontId 没有字重，只能换面；系统没有 Bold 等宽面时不注册，调用方退回常规等宽。
    if let Some((_, data)) = load_mono_bold_face(&db) {
        // 基线补偿：egui 每个 section 按**自己的字体族**算基线
        // （`text_layout.rs`: `ascent + 0.5*(line_height - row_height)`），
        // 中文面的 ascent 占比约 1.0 em、Consolas 只有 0.74 em，于是同一行里
        // 等宽数字会比中文高约 3pt（14pt 下）。`FontTweak::y_offset_factor` 只挪
        // 光栅化位置、不影响排版，正好用来把等宽字形压回同一基线。
        let shift = fonts
            .font_data
            .get(CJK_FONT_NAME)
            .and_then(|cjk| baseline_shift_em(cjk.bytes(), data.bytes()))
            .unwrap_or(0.0);
        let mut data = data;
        data.tweak.y_offset_factor = shift;
        fonts
            .font_data
            .insert(MONO_BOLD_FAMILY.to_string(), Arc::new(data));
        fonts.families.insert(
            FontFamily::Name(MONO_BOLD_FAMILY.into()),
            vec![MONO_BOLD_FAMILY.to_string(), CJK_FONT_NAME.to_string()],
        );
    }
}

/// 把中文字体挂进正文字体链。
///
/// egui 默认的 Proportional 链是 `["Ubuntu-Light", "egui-icons"]`，而 Ubuntu-Light 是
/// **Light(300) 字重**。中文若落在链尾，拉丁字母、数字、半角标点全部落在
/// Ubuntu-Light 上，和常规字重的中文混排时整篇显得发细、发虚；界面里大量 `.strong()`
/// 在 egui 0.37 只换颜色不改字重（`font_id.rs` 里字重仍是 TODO），补不回来。
///
/// 所以 Proportional 把中文字体插到**链首**：中文和它自带的西文字形同属常规字重，
/// 粗细一致；egui 的图标字体（special_emojis 里的 OS_GIT 等）留在链尾兜底。
///
/// 会掉到雅黑这类比例字体上，等宽就没了。
fn attach_cjk(fonts: &mut FontDefinitions, font_data: FontData) {
    fonts
        .font_data
        .insert(CJK_FONT_NAME.to_owned(), Arc::new(font_data));

    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    proportional.retain(|name| name != CJK_FONT_NAME);
    proportional.insert(0, CJK_FONT_NAME.to_owned());

    let monospace = fonts.families.entry(FontFamily::Monospace).or_default();
    monospace.retain(|name| name != CJK_FONT_NAME);
    monospace.push(CJK_FONT_NAME.to_owned());
}

/// 挑一个能显示中文的系统字体，返回 (显示名, 字体数据)。
pub fn pick_cjk_font(db: &Database) -> Option<(String, FontData)> {
    for name in PREFERRED_FAMILIES {
        if let Some(found) = load_by_family(db, name) {
            return Some(found);
        }
    }
    load_first_cjk_face(db)
}

fn load_by_family(db: &Database, name: &str) -> Option<(String, FontData)> {
    let query = Query {
        families: &[Family::Name(name)],
        ..Query::default()
    };
    let id = db.query(&query)?;
    if !has_cjk(db, id) {
        return None;
    }
    let family = db
        .face(id)
        .and_then(|face| face.families.first().map(|(name, _)| name.clone()))
        .unwrap_or_else(|| name.to_owned());
    Some((family, load_face(db, id)?))
}

/// 按字重挑一个**含中文字形**的字体面（Medium / Bold）。
///
/// 只有「同族名的常规面之外，系统里确实还有这个字重」才算成功；查不到就返回 None，
/// 由调用方继续用常规字体族（宁可细一点，也不要用叠画伪造粗体）。
#[cfg(not(target_os = "android"))]
fn load_weight_face(db: &Database, weight: Weight) -> Option<(String, FontData)> {
    for name in PREFERRED_FAMILIES {
        let query = Query {
            families: &[Family::Name(name)],
            weight,
            ..Query::default()
        };
        let Some(id) = db.query(&query) else {
            continue;
        };
        let face = db.face(id)?;
        // fontdb 的 query 在找不到精确字重时会回退到最接近的面：
        // 回退到常规面就说明系统里没有这个字重，直接放弃。
        if face.weight != weight || !has_cjk(db, id) {
            continue;
        }
        let family = face
            .families
            .first()
            .map(|(name, _)| name.clone())
            .unwrap_or_else(|| name.to_string());
        return Some((family, load_face(db, id)?));
    }
    None
}

/// 挑一个等宽字体面（口径）。
#[cfg(not(target_os = "android"))]
fn load_mono_face(db: &Database) -> Option<(String, FontData)> {
    for name in MONO_PREFERRED {
        let query = Query {
            families: &[Family::Name(name)],
            ..Query::default()
        };
        if let Some(id) = db.query(&query) {
            let family = db
                .face(id)
                .and_then(|face| face.families.first().map(|(name, _)| name.clone()))
                .unwrap_or_else(|| name.to_string());
            return Some((family, load_face(db, id)?));
        }
    }
    None
}

/// 计算等宽面相对中文字的基线补偿系数（单位：em）。
///
/// 同一行里不同字体族的字形，egui 按**各自**的 `ascent` 定位基线
/// （`epaint/text_layout.rs`）：
///
/// ```text
/// glyph.y = face_ascent + 0.5 * (line_height - face_row_height)
/// ```
///
/// 中文字体（雅黑 ascent 2167 / upm 2048 ≈ 1.058em）与等宽字体（Consolas
/// ascent 1521 / upm 2048 ≈ 0.743em、lineGap 350）算出来的 y 差约 0.24em ——
/// 14pt 下约 3.4pt，看上去就是「数字比中文高半截」。
/// `FontTweak::y_offset_factor` 只挪光栅化位置、不参与排版，正好把等宽字形
/// 压回同一条基线。返回要下移的 em 数（正数 = 下移，与 `y_offset_factor` 同号）。
#[cfg(not(target_os = "android"))]
fn baseline_shift_em(cjk_bytes: &[u8], mono_bytes: &[u8]) -> Option<f32> {
    let cjk = ttf_parser::Face::parse(cjk_bytes, 0).ok()?;
    let mono = ttf_parser::Face::parse(mono_bytes, 0).ok()?;
    // 都以 em 为单位比较，所以先各自除以自己的 upm。
    let unit = |face: &ttf_parser::Face| {
        let upm = f32::from(face.units_per_em());
        if upm <= 0.0 {
            return None;
        }
        let scale = 1.0 / upm;
        let ascent = f32::from(face.ascender()) * scale;
        let descent = f32::from(face.descender()) * scale;
        let gap = f32::from(face.line_gap()) * scale;
        Some((ascent, ascent - descent + gap))
    };
    let (cjk_ascent, cjk_row) = unit(&cjk)?;
    let (mono_ascent, mono_row) = unit(&mono)?;
    // 与 epaint 的公式同形；行高取正文的 1.4em（只影响两个 row_height 的半个差值）。
    let line_height = 1.4_f32;
    let cjk_y = cjk_ascent + 0.5 * (line_height - cjk_row);
    let mono_y = mono_ascent + 0.5 * (line_height - mono_row);
    Some(cjk_y - mono_y)
}

/// 挑一个**粗体**等宽面（行内代码的字重）。
///
/// 与 [`load_weight_face`] 同一条判断：fontdb 找不到精确字重时会回退到最接近的面，
/// 回退到常规面就说明系统里没有 Bold 等宽字体，返回 None 让调用方继续用常规等宽面。
#[cfg(not(target_os = "android"))]
fn load_mono_bold_face(db: &Database) -> Option<(String, FontData)> {
    for name in MONO_PREFERRED {
        let query = Query {
            families: &[Family::Name(name)],
            weight: Weight::BOLD,
            ..Query::default()
        };
        let Some(id) = db.query(&query) else {
            continue;
        };
        if db.face(id).is_none_or(|face| face.weight != Weight::BOLD) {
            continue;
        }
        let family = db
            .face(id)
            .and_then(|face| face.families.first().map(|(name, _)| name.clone()))
            .unwrap_or_else(|| name.to_string());
        return Some((family, load_face(db, id)?));
    }
    None
}

fn load_first_cjk_face(db: &Database) -> Option<(String, FontData)> {
    let ids: Vec<fontdb::ID> = db.faces().map(|face| face.id).collect();
    ids.into_iter().find_map(|id| {
        if !has_cjk(db, id) {
            return None;
        }
        let family = db
            .face(id)
            .and_then(|face| face.families.first().map(|(name, _)| name.clone()))
            .unwrap_or_else(|| "unknown".to_owned());
        Some((family, load_face(db, id)?))
    })
}

fn load_face(db: &Database, id: fontdb::ID) -> Option<FontData> {
    db.with_face_data(id, |data, index| {
        FontData::from_blob(Arc::new(data.to_vec()), index)
    })
}

fn has_cjk(db: &Database, id: fontdb::ID) -> bool {
    db.with_face_data(id, |data, index| {
        ttf_parser::Face::parse(data, index)
            .map(|face| face.glyph_index(CJK_PROBE).is_some())
            .unwrap_or(false)
    })
    .unwrap_or(false)
}

/// ✦ 装饰字符（摘要按钮的星光）字体族名。
pub const SPARKLE_FAMILY: &str = "sparkle";
/// 摘要按钮星光用到的字符：U+2726 BLACK FOUR POINTED STAR。
#[cfg(not(target_os = "android"))]
const SPARKLE_PROBE: char = '\u{2726}';
/// 常见的、含 U+2726 的字体族（Windows / macOS / Linux 各挑一个）。
#[cfg(not(target_os = "android"))]
const SPARKLE_PREFERRED: &[&str] = &[
    "Segoe UI Symbol",
    "Segoe UI Symbol UI",
    "Apple Symbols",
    "DejaVu Sans",
    "Noto Sans Symbols",
    "Noto Sans Symbols2",
    "Arial Unicode MS",
];
/// 系统里有没有找到含 ✦ 的字体（没找到时调用方退回手画四角星）。
static SPARKLE_AVAILABLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 是否可以用字符 ✦ 画星光（`install_system_font` 里探测结果）。
pub fn sparkle_font_available() -> bool {
    SPARKLE_AVAILABLE.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(not(target_os = "android"))]
fn has_glyph(db: &Database, id: fontdb::ID, ch: char) -> bool {
    db.with_face_data(id, |data, index| {
        ttf_parser::Face::parse(data, index)
            .map(|face| face.glyph_index(ch).is_some())
            .unwrap_or(false)
    })
    .unwrap_or(false)
}

/// 挑一个含 ✦ 的系统字体面：先按常见族名查，再全表扫 cmap。
#[cfg(not(target_os = "android"))]
fn load_sparkle_face(db: &Database) -> Option<(String, FontData)> {
    for name in SPARKLE_PREFERRED {
        let query = Query {
            families: &[Family::Name(name)],
            ..Query::default()
        };
        if let Some(id) = db.query(&query) {
            if has_glyph(db, id, SPARKLE_PROBE) {
                return Some(((*name).to_owned(), load_face(db, id)?));
            }
        }
    }
    let ids: Vec<fontdb::ID> = db.faces().map(|face| face.id).collect();
    ids.into_iter().find_map(|id| {
        if !has_glyph(db, id, SPARKLE_PROBE) {
            return None;
        }
        let family = db
            .face(id)
            .and_then(|face| face.families.first().map(|(name, _)| name.clone()))
            .unwrap_or_else(|| "sparkle".to_owned());
        Some((family, load_face(db, id)?))
    })
}

/// 打印选中的字体家族（cargo test -- --nocapture 可见）。
#[cfg(test)]
pub fn describe_choice() -> String {
    let mut db = Database::new();
    db.load_system_fonts();
    match pick_cjk_font(&db) {
        Some((family, _)) => format!("{family}（共 {} 个字体面）", db.len()),
        None => "未找到含中文的字体".to_owned(),
    }
}

/// 中等字重的 FontId（对应CSS `font-weight: 500`）；系统没有 Medium 面时退回常规。
pub fn medium_font(size: f32) -> eframe::egui::FontId {
    named_or_proportional(MEDIUM_FAMILY, size)
}

/// 等级徽章数字用的字体面（`ui::components::rating_badge` 从它取字形轮廓）。
///
/// 这里从系统里挑同样粗的一个面
/// 找不到就依次退到 Medium / Bold / 常规；连含数字轮廓的系统字体都没有时
/// （Android 的 fontdb 不认系统字体目录），退到随包的 `assets/fonts/apple.ttf`，
/// 保证任何平台都能刻出数字。
///
/// 只查一次：字体字节装进 `OnceLock` 后与进程同寿命，所以返回的 `Face<'static>` 一直有效。
pub fn rating_font_face() -> Option<&'static ttf_parser::Face<'static>> {
    static FACE: OnceLock<Option<ttf_parser::Face<'static>>> = OnceLock::new();
    FACE.get_or_init(|| {
        let mut db = Database::new();
        db.load_system_fonts();
        for weight in [Weight::BOLD, Weight::MEDIUM, Weight::NORMAL] {
            for name in PREFERRED_FAMILIES {
                let query = Query {
                    families: &[Family::Name(name)],
                    weight,
                    ..Query::default()
                };
                let Some(id) = db.query(&query) else { continue };
                let Some(face) = db.face(id) else { continue };
                // fontdb 找不到精确字重时会回退到最接近的面：回退到常规面就不算命中。
                if face.weight != weight {
                    continue;
                }
                if !rating_digits_available(&db, id) {
                    continue;
                }
                if let Some(parsed) = leak_face(&db, id) {
                    return Some(parsed);
                }
            }
        }
        // 有中文字体但没有对应字重：用常规面刻数字，总比不画好；先找同时含中文的，
        // 再找任意含数字轮廓的（符号字体 / Android 上系统字体可能一个都看不到）。
        let mut chosen = None;
        for face in db.faces() {
            if !rating_digits_available(&db, face.id) {
                continue;
            }
            if chosen.is_none() {
                chosen = Some(face.id);
            }
            if has_cjk(&db, face.id) {
                chosen = Some(face.id);
                break;
            }
        }
        chosen
            .and_then(|id| leak_face(&db, id))
            .or_else(bundled_rating_face)
    })
    .as_ref()
}

/// 字体面是否真的能画出 0-9 的轮廓（只有 cmap 映射、没有 `glyf`/CFF 轮廓的不算）。
fn rating_face_has_digits(face: &ttf_parser::Face<'_>) -> bool {
    struct Probe;
    impl ttf_parser::OutlineBuilder for Probe {
        fn move_to(&mut self, _x: f32, _y: f32) {}
        fn line_to(&mut self, _x: f32, _y: f32) {}
        fn quad_to(&mut self, _x1: f32, _y1: f32, _x: f32, _y: f32) {}
        fn curve_to(&mut self, _x1: f32, _y1: f32, _x2: f32, _y2: f32, _x: f32, _y: f32) {}
        fn close(&mut self) {}
    }
    ('0'..='9').all(|ch| {
        let Some(gid) = face.glyph_index(ch) else {
            return false;
        };
        face.outline_glyph(gid, &mut Probe).is_some()
    })
}

/// 不复制字体字节地探测某个系统字体面是否含完整数字轮廓。
fn rating_digits_available(db: &Database, id: fontdb::ID) -> bool {
    db.with_face_data(id, |data, index| {
        ttf_parser::Face::parse(data, index)
            .map(|face| rating_face_has_digits(&face))
            .unwrap_or(false)
    })
    .unwrap_or(false)
}

/// 系统字体都不可用时的数字兜底：随包 emoji 字体里有 0-9 的轮廓（无 `!`，由徽章自绘）。
fn bundled_rating_face() -> Option<ttf_parser::Face<'static>> {
    let bytes = crate::assets::bytes("assets/fonts/apple.ttf");
    if bytes.is_empty() {
        return None;
    }
    let face = ttf_parser::Face::parse(bytes, 0).ok()?;
    rating_face_has_digits(&face).then_some(face)
}

/// 把字体数据解析成 `Face<'static>`。
///
/// 字体字节用 `Box::leak` 交给进程（与 egui `FontData` 的 `Arc` 持有方式同理，只做一次），
/// 之后不再移动或释放，因此切片借用可以安全地延长到 `'static`。
fn leak_face(db: &Database, id: fontdb::ID) -> Option<ttf_parser::Face<'static>> {
    let index = db.face(id)?.index;
    let data = db.with_face_data(id, |data, _| data.to_vec())?;
    let bytes: &'static [u8] = Box::leak(data.into_boxed_slice());
    ttf_parser::Face::parse(bytes, index).ok()
}

/// 粗体 FontId（对应CSS `font-weight: 700`）；系统没有 Bold 面时退回常规。
pub fn bold_font(size: f32) -> eframe::egui::FontId {
    named_or_proportional(BOLD_FAMILY, size)
}

/// 等宽 FontId（对应CSS `font-family: ui-monospace, …, Consolas, monospace`）。
pub fn mono_font(size: f32) -> eframe::egui::FontId {
    match FONTS.get() {
        Some(fonts)
            if fonts
                .families
                .contains_key(&FontFamily::Name(MONO_FAMILY.into())) =>
        {
            eframe::egui::FontId::new(size, FontFamily::Name(MONO_FAMILY.into()))
        }
        _ => eframe::egui::FontId::monospace(size),
    }
}

/// 粗体等宽 FontId（行内代码：等宽 + `font-weight: 600`）。
///
/// 系统里没有 Bold 等宽面时退回常规等宽面（宁可细一档，也不要用叠画伪造粗体）。
pub fn mono_bold_font(size: f32) -> eframe::egui::FontId {
    match FONTS.get() {
        Some(fonts)
            if fonts
                .families
                .contains_key(&FontFamily::Name(MONO_BOLD_FAMILY.into())) =>
        {
            eframe::egui::FontId::new(size, FontFamily::Name(MONO_BOLD_FAMILY.into()))
        }
        _ => mono_font(size),
    }
}

/// 命中具名字重族就用它，否则退回常规比例字体。
fn named_or_proportional(family: &str, size: f32) -> eframe::egui::FontId {
    match FONTS.get() {
        Some(fonts)
            if fonts
                .families
                .contains_key(&FontFamily::Name(family.into())) =>
        {
            eframe::egui::FontId::new(size, FontFamily::Name(family.into()))
        }
        _ => eframe::egui::FontId::proportional(size),
    }
}

/// 安装字体表 + 应用浅色视觉。
pub fn setup(ctx: &Context) -> Theme {
    if let Some(fonts) = FONTS.get() {
        ctx.set_fonts((**fonts).clone());
    }
    let theme = Theme::default();
    apply(ctx, theme);
    theme
}

/// 应用（或切换）视觉基线。
pub fn apply(ctx: &Context, theme: Theme) {
    // Apple Color Emoji 必须进入 egui 全局字形链，不能只给消息正文补贴图。
    crate::ui::components::emoji::install(ctx);
    let dark = is_dark();
    let mut visuals = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    visuals.panel_fill = theme.window_bg();
    visuals.window_fill = theme.window_bg();
    // 输入框底色：亚克力下用半透明，保留模糊
    // 注意用 from_rgba_unmultiplied：premultiplied 传白色 RGB 会变成“不透明白”，
    // 滚动条轨道也靠这个颜色，用 premultiplied 会画成一条 3px 白线
    visuals.extreme_bg_color = if theme.acrylic {
        if dark {
            Color32::from_rgba_unmultiplied(0x20, 0x24, 0x2a, 0x8c)
        } else {
            Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 0x8c)
        }
    } else if dark {
        Color32::from_rgb(0x24, 0x28, 0x2e)
    } else {
        Color32::from_rgb(0xf3, 0xf4, 0xf6)
    };
    visuals.faint_bg_color = if dark {
        Color32::from_rgb(0x1f, 0x22, 0x27)
    } else {
        Color32::from_rgb(0xfa, 0xfb, 0xfc)
    };
    visuals.hyperlink_color = brand();
    visuals.selection.bg_fill = brand_soft();
    visuals.override_text_color = Some(text_primary());
    // 滚动条滑块的颜色：`ScrollStyle::foreground_color = true` 时 egui 直接拿
    // `widgets.inactive.fg_stroke.color` 当滑块底色，再乘下面那两档不透明度。
    // 是 rgba(100,116,139,.38)（深色 rgba(255,255,255,.2)）
    // 所以底色改成 slate-500 / 纯白，浓淡交给 active / interact 不透明度。
    visuals.widgets.inactive.fg_stroke.color = if dark {
        Color32::from_rgb(0xff, 0xff, 0xff)
    } else {
        Color32::from_rgb(0x64, 0x74, 0x8b)
    };
    // egui 0.37 起明暗各有一套 Style/Visuals，两套都写成同一套，
    // 避免系统主题把控件刷成另一种颜色
    for scheme in [eframe::egui::Theme::Light, eframe::egui::Theme::Dark] {
        ctx.set_visuals_of(scheme, visuals.clone());
    }
    ctx.set_visuals(visuals);

    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = eframe::egui::vec2(8.0, 6.0);
        style.spacing.button_padding = eframe::egui::vec2(10.0, 5.0);
        // 滚动条：浮在内容上、默认隐形、悬停才现（custom-scrollbar 的观感）。
        // egui 默认的 solid 滚动条会把整条轨道涂成 extreme_bg_color——
        // 浅色模式下那是一道 3px 的白线，再加上深灰滑块，看着非常脏。
        let mut scroll = eframe::egui::style::ScrollStyle::floating();
        // 触控/拖拽滚动到边界就停住：关闭 egui 0.38 的橡皮筋过滚。
        // 开着过滚会拖出一大段空白（文本停在边界不动），用户看到的就是
        // 「还能往下滑但文字位置不变」；资料页这类长页最明显。硬停比过滚回弹更接近预期。
        scroll.kinetic.rubber_band = false;
        scroll.bar_width = 8.0;
        scroll.floating_width = 4.0;
        scroll.floating_allocated_width = 0.0;
        scroll.handle_min_length = 24.0;
        scroll.dormant_handle_opacity = 0.0;
        // 浓淡照 web：thumb rgba(100,116,139,.38)，hover rgba(71,85,105,.55)；
        // 深色是 rgba(255,255,255,.2)，悬停略提亮
        scroll.active_handle_opacity = if dark { 0.20 } else { 0.38 };
        scroll.interact_handle_opacity = if dark { 0.32 } else { 0.55 };
        // 轨道完全不画：只留滑块
        scroll.dormant_background_opacity = 0.0;
        scroll.active_background_opacity = 0.0;
        scroll.interact_background_opacity = 0.0;
        style.spacing.scroll = scroll;
    });
    let _ = Style::default();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touch_scroll_stops_hard_at_edges() {
        let ctx = Context::default();
        crate::ui::components::emoji::install(&ctx);
        apply(&ctx, Theme::default());
        let rubber = ctx.global_style().spacing.scroll.kinetic.rubber_band;
        assert!(!rubber, "滚动区必须在边界停住，不能继续过滚出空白再回弹");
    }

    /// 语义色可被设置覆盖（外观 → 主题 → 语义色），复位后回到默认值。
    #[test]
    fn semantic_colors_follow_settings() {
        set_semantic(
            Rgb::from_rgb(1, 2, 3),
            Rgb::from_rgb(4, 5, 6),
            Rgb::from_rgb(7, 8, 9),
        );
        assert_eq!(success(), Color32::from_rgb(1, 2, 3));
        assert_eq!(warning(), Color32::from_rgb(4, 5, 6));
        assert_eq!(error(), Color32::from_rgb(7, 8, 9));
        // 复位：全局原子量，别的用例还指着默认色。
        set_semantic(SUCCESS_RGB, WARNING_RGB, ERROR_RGB);
        assert_eq!(success(), Color32::from(SUCCESS_RGB));
        assert_eq!(warning(), Color32::from(WARNING_RGB));
        assert_eq!(error(), Color32::from(ERROR_RGB));
    }

    /// 中文字体必须在 Proportional 链首（否则拉丁字母落到 Ubuntu-Light 细体上），
    #[test]
    fn cjk_font_leads_proportional_chain() {
        let mut fonts = FontDefinitions::default();
        attach_cjk(&mut fonts, FontData::from_static(b"\x00\x01\x00\x00"));

        let proportional = fonts.families.get(&FontFamily::Proportional).unwrap();
        assert_eq!(
            proportional.first().map(String::as_str),
            Some(CJK_FONT_NAME)
        );
        // egui 自带的图标兜底字体不能被挤掉
        assert!(proportional.iter().any(|name| name == "egui-icons"));
        assert_eq!(
            proportional
                .iter()
                .filter(|name| name.as_str() == CJK_FONT_NAME)
                .count(),
            1
        );

        let monospace = fonts.families.get(&FontFamily::Monospace).unwrap();
        assert_eq!(monospace.first().map(String::as_str), Some("Hack"));
        assert_eq!(monospace.last().map(String::as_str), Some(CJK_FONT_NAME));
    }

    /// 行内代码的基线补偿：等宽面要比中文字体下移（不同系统的中文字体 / 等宽字体
    /// 度量不同，Ubuntu runner 的 Noto Sans CJK SC + DejaVu Sans Mono 实测约 0.09em，
    /// 其他环境约 0.24em；只要求明确向下且量级合理）。
    ///
    /// （`ascent + 0.5*(line_height - row_height)`），中文面 ascent ≈ 1.06em、
    /// Consolas ≈ 0.74em + 0.17em lineGap，两者差约 0.24em。
    #[test]
    fn mono_bold_face_shifts_down_to_cjk_baseline() {
        let mut db = Database::new();
        db.load_system_fonts();
        let Some((cjk_name, cjk)) = pick_cjk_font(&db) else {
            println!("跳过：本机没有中文字体");
            return;
        };
        let Some((mono_name, mono)) = load_mono_bold_face(&db) else {
            println!("跳过：本机没有 Bold 等宽面");
            return;
        };
        let shift = baseline_shift_em(cjk.bytes(), mono.bytes())
            .unwrap_or_else(|| panic!("{cjk_name} / {mono_name} 都应能解析"));
        // 中文比等宽高，所以偏移为正（下移）；量级应在 0.05–0.4em 之间。
        assert!(
            (0.05..=0.4).contains(&shift),
            "{cjk_name} vs {mono_name} 的基线补偿应为明显正值（约 0.09–0.24em），实际 {shift:.3}"
        );
    }

    /// 运行时确认拉丁字母在正文字体链里由中文字体渲染（不是 Ubuntu-Light 细体）。
    #[test]
    fn latin_glyph_resolves_to_cjk_font() {
        let mut db = Database::new();
        db.load_system_fonts();
        let Some((family, data)) = pick_cjk_font(&db) else {
            println!("跳过：本机没有中文字体");
            return;
        };
        let mut fonts = FontDefinitions::default();
        attach_cjk(&mut fonts, data);

        let ctx = Context::default();
        ctx.set_fonts(fonts);
        // 字形表在第一次 run 之前还没建好
        let mut primed = ctx.run_ui(eframe::egui::RawInput::default(), |_| {});
        primed.textures_delta.clear();
        let resolved = ctx.fonts_mut(|f| {
            let map = f.characters(&FontFamily::Proportional);
            ["A", "中"]
                .into_iter()
                .map(|probe| {
                    let first = probe.chars().next().unwrap();
                    let name = map
                        .get(&first)
                        .and_then(|list| list.first())
                        .cloned()
                        .unwrap_or_default();
                    (probe, name)
                })
                .collect::<Vec<_>>()
        });
        println!("选中的字体: {family}；字形归属: {resolved:?}");
        for (probe, name) in &resolved {
            assert_eq!(
                name, CJK_FONT_NAME,
                "{probe} 应由中文字体渲染，实际是 {name}"
            );
        }
    }

    #[test]
    fn discovers_cjk_font_without_hardcoded_path() {
        let choice = describe_choice();
        println!("选中的字体: {choice}");
        assert!(!choice.starts_with("未找到"), "{choice}");
    }

    /// 7 组内置头像渐变互不相同，且下标取模（调用方传任意 accent 都不越界）。
    #[test]
    fn avatar_gradients_are_distinct() {
        for i in 0..AVATAR_GRADIENTS.len() {
            let (top, bottom) = avatar_gradient(i);
            assert_ne!(top, bottom, "渐变 {i} 的顶色和底色相同");
            assert_eq!(
                AVATAR_GRADIENTS[i],
                avatar_gradient(i + AVATAR_GRADIENTS.len()),
                "渐变下标应取模"
            );
        }
    }

    /// 标题哈希与 web avatar.vue 的 hashAccentId 一致：同一标题稳定、取值在 0..7。
    #[test]
    fn avatar_color_index_matches_web_hash() {
        assert_eq!(avatar_color_index("林晚"), avatar_color_index("林晚"));
        assert!(avatar_color_index("tdeeeg 更新日志") < AVATAR_GRADIENTS.len());
        // h = h*31 + charCode（"A" = 65 → 65 % 7 = 2）
        assert_eq!(avatar_color_index("A"), 2);
    }

    /// 查看器舞台底是半透明压暗：既不能是全不透明（会挡住底下的界面），
    /// 也不能全透明（画面没有衬底）。
    #[test]
    fn viewer_backdrop_is_translucent_dim() {
        let previous = is_dark();
        for dark in [false, true] {
            set_dark(dark);
            let c = viewer_backdrop();
            assert!(c.a() > 0 && c.a() < 255, "dark={dark} 舞台底应为半透明压暗");
        }
        set_dark(previous);
    }

    /// 消息页玻璃面：浅色必须明显更白（近白 92.5%），深色保持原来的 70% 深灰；
    /// 顶部磨砂白雾只加在浅色，深色仍是透明 tint 的纯模糊。
    #[test]
    fn message_surfaces_are_whiter_only_in_light_theme() {
        let light = message_glass_surface_for(false).to_srgba_unmultiplied();
        let dark = message_glass_surface_for(true).to_srgba_unmultiplied();
        assert_eq!(light, [0xff, 0xff, 0xff, 236]);
        assert_eq!(dark, [0x2c, 0x2c, 0x2c, 178]);
        assert!(
            light[3] > 178 + 40,
            "浅色玻璃面必须比旧 70% 白明显更白，否则阴影透出仍发灰"
        );
        let light_tint = message_top_glass_tint_for(false).to_srgba_unmultiplied();
        assert_eq!(light_tint, [0xff, 0xff, 0xff, 128]);
        assert_eq!(message_top_glass_tint_for(true).a(), 0, "深色顶部不带白雾");
    }

    /// soft 选中胶囊取主题色浅底档：换主题色必须跟着变色（不再写死蓝色）。
    #[test]
    fn folder_soft_indicator_follows_accent() {
        let previous_dark = is_dark();
        let previous_accent = accent();
        struct Restore(bool, Color32);
        impl Drop for Restore {
            fn drop(&mut self) {
                set_dark(self.0);
                let c = self.1;
                set_accent(Rgb::from_rgb(c.r(), c.g(), c.b()));
            }
        }
        let _restore = Restore(previous_dark, previous_accent);
        for dark in [false, true] {
            set_dark(dark);
            set_accent(DEFAULT_ACCENT_RGB);
            let blue = folder_soft_indicator();
            set_accent(Rgb::from_rgb(0xe1, 0x60, 0x4d));
            let red = folder_soft_indicator();
            assert_ne!(blue, red, "dark={dark} 胶囊底应跟着主题色变");
            assert!(
                red.r() > blue.r() && red.b() < blue.b(),
                "dark={dark} 换成红色主题后红色分量应上升、蓝色分量应下降"
            );
        }
    }

    /// 对端强调色：浅色取内置头像色板深端、深色取亮端，越界按色板长度取模，None 回退链接蓝。
    #[test]
    fn peer_accent_color_uses_avatar_palette_ends() {
        for (index, &(top, bottom)) in AVATAR_GRADIENTS.iter().enumerate() {
            assert_eq!(
                peer_accent_palette_color(index, false),
                bottom,
                "浅色主题 accent {index} 应取深端"
            );
            assert_eq!(
                peer_accent_palette_color(index, true),
                top,
                "深色主题 accent {index} 应取亮端"
            );
            // 越界取模：u8 传进来最多 255，7 的倍数应回到色板首项。
            let wrapped = index + AVATAR_GRADIENTS.len();
            assert_eq!(peer_accent_palette_color(wrapped, false), bottom);
            assert_eq!(peer_accent_palette_color(wrapped, true), top);
        }
        assert_eq!(peer_accent_color(None), link(), "无 accent 应回退 link()");
        let wrapped = peer_accent_color(Some(250));
        let (top, bottom) = AVATAR_GRADIENTS[usize::from(250u8) % AVATAR_GRADIENTS.len()];
        assert!(
            wrapped == top || wrapped == bottom,
            "越界 accent 应取模到有效色板项"
        );
    }
}
