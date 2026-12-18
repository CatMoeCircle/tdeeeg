//! 对话壁纸绘制：纯色 / 垂直渐变 + 主题遮罩 + 圆角。
//!
//! 为什么单独一个模块：设置页的预览卡和应用内的右侧对话区必须走同一套绘制，
//! 否则「预览里看到的」和「实际生效的」会慢慢漂移。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};

use eframe::egui::{self, Color32, CornerRadius, Painter, Pos2, Rect, Ui, Vec2};

use crate::paint::Rgb;
use crate::settings::{Settings, Wallpaper};
use crate::store::chat_background::{self as bg_store, BackgroundFill, BackgroundKind};
use crate::theme;
use crate::ui::components::chat_background as bg_paint;
#[cfg(windows)]
use crate::ui::layout::video_wallpaper;

/// 在 rect 里画壁纸（含圆角与遮罩）；Default 时画主题内容区底色。
/// 「全屏显示壁纸」是否生效：本地图片 / 视频 / 纯色 / 渐变直接看开关；
/// `Default` 只有在有云端默认背景（图案 / 填充 / 云端图片，setDefaultBackground 后）时才铺满，
/// 否则仍是主题底色。旧判断 `wallpaper != Default` 把云端图案背景整个排除在全屏之外。
/// 默认壁纸取哪一套：深色主题 + 「深色模式下使用深色壁纸」开启时才用深色那套。
///
/// 设置 → 外观 → 对话壁纸 → 深色壁纸；关掉后深色模式也用浅色那套
/// （TDLib 的 `updateDefaultBackground` / `getInstalledBackgrounds` 都是按
/// `for_dark_theme` 两套存的，这里只决定聊天区读哪一套）。
fn wallpapers_for_dark(settings: &Settings) -> bool {
    theme::is_dark() && settings.appearance_extra.wallpaper_dark_mode
}

pub fn fullscreen_active(settings: &Settings) -> bool {
    if !settings.wallpaper_fullscreen {
        return false;
    }
    if settings.wallpaper != Wallpaper::Default {
        return true;
    }
    bg_store::with_default_background(wallpapers_for_dark(settings), |view| view.is_some())
}

pub fn paint(ui: &Ui, rect: Rect, corners: CornerRadius, settings: &Settings) {
    paint_with_bleed(ui, rect, corners, settings, 1.0);
}

/// 同 `paint`，但媒体层的外扩量可调。
///
/// 外扩的用途：媒体贴图自己的圆角 AA 边要和「底下的不透明底色」分开，
/// 否则深色壁纸下卡片圆角会有一圈白边。所以只有「下面真的铺了一层不透明色」时
/// 才外扩（预览卡、非全屏的对话区）；直接铺在窗口透明层上（全屏壁纸那张大卡片）
/// 必须传 0.0——外扩出来的 1pt 会压在卡片圆角外侧，形成一条沿边的像素描边。
pub fn paint_with_bleed(
    ui: &Ui,
    rect: Rect,
    corners: CornerRadius,
    settings: &Settings,
    bleed: f32,
) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    // 离开壁纸页后及时释放不再被点亮的文档贴图（图案图块 / 原图都是显存）。
    // 聊天区每帧都会走到这里，同一帧内只真正执行一次（见 evict_stale_textures）。
    bg_paint::evict_stale_textures(ui.ctx());
    // 图片 / 视频壁纸：按 cover 铺满，圆角/遮罩照旧
    let wallpaper = settings.wallpaper;
    if matches!(wallpaper, Wallpaper::Image | Wallpaper::Video) {
        let tex = media_texture(ui.ctx(), settings);
        match tex {
            // 遮罩跟着外扩后的矩形一起画：只扩媒体不扩遮罩的话，卡片最外圈会有一圈
            // 没压白的饱和色边（看着就像一条描边）
            Some(tex) => paint_media(
                ui.painter(),
                rect,
                corners,
                &tex,
                settings.wallpaper_overlay,
                bleed,
            ),
            // 还没解码完（或路径丢了）：先铺主题底色，别透出下面的东西
            None => {
                ui.painter().rect_filled(rect, corners, theme::detail_bg());
                paint_overlay(ui.painter(), rect, corners, settings.wallpaper_overlay);
            }
        }
        return;
    }
    let (top, bottom) = {
        let (t, b) = wallpaper.colors();
        (Color32::from(t), Color32::from(b))
    };
    if wallpaper == Wallpaper::Default {
        // 云端默认背景（TDLib updateDefaultBackground / setDefaultBackground）：
        // 走 chat_background 同一套绘制（填充 / 图案 / 图片），「设置 → 壁纸 → 点一张
        // Telegram 壁纸」才会立刻在聊天区与设置页预览卡生效。
        let painted = bg_store::with_default_background(wallpapers_for_dark(settings), |view| {
            let Some(view) = view else {
                return false;
            };
            let texture = bg_paint::document_texture(ui, view);
            bg_paint::paint(ui, rect, corners, view, theme::is_dark(), texture.as_ref());
            paint_overlay(ui.painter(), rect, corners, settings.wallpaper_overlay);
            true
        });
        if painted {
            return;
        }
        ui.painter().rect_filled(rect, corners, theme::detail_bg());
        return;
    }
    if wallpaper.is_gradient() {
        paint_gradient(ui.painter(), rect, corners, top, bottom);
    } else {
        ui.painter().rect_filled(rect, corners, top);
    }
    paint_overlay(ui.painter(), rect, corners, settings.wallpaper_overlay);
}

/// 遮罩色（不透明版本）：浅色压白、深色压黑，壁纸是背景不能抢走文字。
fn overlay_rgb() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgb(0x0b, 0x12, 0x20)
    } else {
        Color32::WHITE
    }
}

/// 遮罩：对应chatWallpaperOverlayOpacity。
fn paint_overlay(painter: &Painter, rect: Rect, corners: CornerRadius, opacity: u8) {
    let opacity = opacity.min(100);
    if opacity == 0 {
        return;
    }
    let color = with_alpha(
        overlay_rgb(),
        ((opacity as f32 / 100.0) * 255.0).round() as u8,
    );
    painter.rect_filled(rect, corners, color);
}

/// 内容卡片矩形（`App::ui` 每帧写入）。
///
/// 壁纸铺满内容区时媒体画的是**整张卡片**（左栏 + 右栏），页头 / 渐隐带的遮罩要按同一个
/// 矩形取 uv，否则会从照片的另一段采样，遮罩下沿露出一条错位的色带。
fn content_card_id() -> egui::Id {
    egui::Id::unique("tdeeeg_content_card_rect")
}

/// 记录内容卡片矩形（`App::ui` 铺完卡片底色后每帧调用一次）。
pub fn set_content_card(ctx: &egui::Context, rect: Rect) {
    ctx.data_mut(|d| d.insert_temp(content_card_id(), rect));
}

/// 取内容卡片矩形；首帧还没铺过卡片时返回 None。
pub fn content_card(ctx: &egui::Context) -> Option<Rect> {
    ctx.data(|d| d.get_temp::<Rect>(content_card_id()))
}

/// 同一个 RGB 换一个 alpha（egui 的 Color32 是预乘色，必须走 unmultiplied 构造）。
pub fn with_alpha(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

/// 取不透明 RGB：Color32 是预乘 alpha 的颜色，带 alpha 的色（亚克力卡片底）
/// 直接读 r()/g()/b() 拿到的是乘过 alpha 的值，会明显偏暗。
fn rgb_of(color: Color32) -> Color32 {
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    Color32::from_rgb(r, g, b)
}

fn lerp_alpha(a: u8, b: u8, t: f32) -> u8 {
    (a as f32 * (1.0 - t) + b as f32 * t)
        .round()
        .clamp(0.0, 255.0) as u8
}

/// 0..1 的 smoothstep：两端斜率为 0。
///
/// 线性 alpha 渐变在起坡/收坡处各有一条「折线」，叠在内容上就是一条能看出来的边；
/// 遮罩要用 smoothstep，才是「逐渐消失」而不是「一条边 + 一块」。
pub fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 页头遮罩：不是「猜一个近似色填上去」，而是把当前背景按 alpha 再铺一遍。
///
/// - 背景是「壁纸 + 遮罩」时，按 full 的渐变映射取该高度处的实际颜色，
///   渐变壁纸下遮罩与背景严格同色，不会出现一条横向色带；
/// - 背景是内容卡片底色时直接用它的真实 RGB（亚克力模式下卡片是半透明的，
///   所以必须取 unmultiplied 值，否则会比背景暗一档）；
/// - alpha 从 alpha_top 渐变到 alpha_bottom（smoothstep 缓动）：不透明处盖住滚动内容，
///   透明处自然收边；alpha_top == alpha_bottom 时就是一块纯遮罩，走单条 rect 快路径；
/// - corners 支持只圆左上角，跟着内容卡片的圆角走，不会糊住窗口底色。
///
/// 为什么不用毛玻璃压页头：毛玻璃是一层有边界的半透明膜，它的下沿必然是一条硬边，
/// 无论底下再补多少渐变都还是「一块」。遮罩色取背景本身，遮罩的边界就和背景同色、
/// 肉眼不可见，内容只会「淡出」。
///
/// 图片壁纸：这里铺的是用 `wallpaper.colors()` 重算出来的背景色，纯色/渐变壁纸与真实
/// 像素严格相等。图片壁纸没有解析式颜色，必须改成「把同一张贴图按同样的 rect/UV 再画
/// 一遍，顶点色带 alpha」（mesh 的顶点色会乘到贴图上），否则会糊出一块和照片不匹配的
/// 色块。目前 Wallpaper 只有纯色/渐变，接图片壁纸时按这条路径扩 `base_at`。
/// `paint_cover` 的参数（参数较多，收进结构体）。
pub struct CoverArgs<'a> {
    pub ui: &'a Ui,
    pub full: Rect,
    pub target: Rect,
    pub corners: CornerRadius,
    pub settings: &'a Settings,
    pub content_bg: Color32,
    pub alpha_top: u8,
    pub alpha_bottom: u8,
}

pub fn paint_cover(args: CoverArgs<'_>) {
    let CoverArgs {
        ui,
        full,
        target,
        corners,
        settings,
        content_bg,
        alpha_top,
        alpha_bottom,
    } = args;
    if target.width() <= 0.0 || target.height() <= 0.0 || full.height() <= 0.0 {
        return;
    }
    // 只有全屏壁纸生效时，`full` 背后才是壁纸。关掉全屏显示或默认壁纸时，
    // 内容卡片 / 详情页背后是纯色底，这里不能凭 wallpaper 字段又把媒体铺回来。
    let wallpaper_backdrop = fullscreen_active(settings);
    // 图片 / 视频壁纸：遮罩/渐隐带都重放同一张贴图的同一段 uv，逐像素对得上
    if wallpaper_backdrop && matches!(settings.wallpaper, Wallpaper::Image | Wallpaper::Video) {
        match media_texture(ui.ctx(), settings) {
            Some(tex) => {
                paint_cover_image(
                    ui,
                    full,
                    target,
                    corners,
                    &tex,
                    alpha_top,
                    alpha_bottom,
                    settings.wallpaper_overlay,
                );
                // 卡片上是「媒体 + 壁纸遮罩（白，opacity%）」，遮罩只重放媒体会比背景更艳；
                // 同一层白再按 mask alpha 叠一遍，页头和卡片才同色
                paint_cover_tint(
                    ui,
                    target,
                    corners,
                    alpha_top,
                    alpha_bottom,
                    settings.wallpaper_overlay,
                );
            }
            // 还没解码完：先按内容底色盖住，别让列表行从页头透出来
            None => {
                ui.painter().rect_filled(target, corners, content_bg);
            }
        }
        return;
    }
    // 云端默认背景：页头渐隐带必须重放同一份背景，否则页头会露出一条与背景不同的
    // 主题色带（图片壁纸重放同一段 uv，填充 / 图案取填充两端的颜色）。
    let cloud = if wallpaper_backdrop && settings.wallpaper == Wallpaper::Default {
        bg_store::with_default_background(wallpapers_for_dark(settings), |view| {
            view.map(|view| {
                let texture = match &view.kind {
                    BackgroundKind::Wallpaper { .. } => bg_paint::document_texture(ui, view),
                    // 图案背景：页头渐隐带重放与背景同尺寸的合成图，不再只取填充两端色。
                    BackgroundKind::Pattern { .. } => {
                        bg_paint::pattern_texture(ui, view, theme::is_dark(), full)
                    }
                    _ => None,
                };
                let (top, bottom) = fill_endpoints(&view.kind);
                (texture, top, bottom)
            })
        })
    } else {
        None
    };
    if let Some((Some(tex), _, _)) = &cloud {
        paint_cover_image(
            ui,
            full,
            target,
            corners,
            tex,
            alpha_top,
            alpha_bottom,
            settings.wallpaper_overlay,
        );
        paint_cover_tint(
            ui,
            target,
            corners,
            alpha_top,
            alpha_bottom,
            settings.wallpaper_overlay,
        );
        return;
    }
    let on_wallpaper = wallpaper_backdrop;
    let (w_top, w_bottom) = match &cloud {
        Some((_, top, bottom)) => (*top, *bottom),
        None => {
            let (t, b) = settings.wallpaper.colors();
            (Color32::from(t), Color32::from(b))
        }
    };
    let overlay = settings.wallpaper_overlay.min(100) as f32 / 100.0;
    let card_rgb = rgb_of(content_bg);
    // 纯色底 + 恒定 alpha（页头那种整块遮罩）：一条 rect 就够，不用拆成几十条
    if !on_wallpaper && alpha_top == alpha_bottom {
        // alpha 全满时直接用卡片底色本身（保留它的半透明），和卡片那一层逐像素一致；
        // 否则按真实 RGB 换 alpha，避免亚克力下遮罩比背景暗一档
        let solid = if alpha_top == 0xff {
            content_bg
        } else {
            with_alpha(card_rgb, alpha_top)
        };
        ui.painter().rect_filled(target, corners, solid);
        return;
    }
    // 壁纸底 + 恒定 alpha（页头那种整块遮罩）：走圆角渐变贴图，
    // 逐行矩形会在圆角内侧留一圈没盖住的底缝
    if alpha_top == alpha_bottom {
        paint_rounded_gradient(
            ui.painter(),
            target,
            corners,
            full,
            theme::blend(w_top, overlay_rgb(), overlay),
            theme::blend(w_bottom, overlay_rgb(), overlay),
            alpha_top,
        );
        return;
    }
    // 纯色/渐变壁纸的渐隐带：颜色和 alpha 都只随 y 变 → 走一条 mesh（逐条 rect 会有 AA 接缝）
    let zero_corners = corners.nw == 0 && corners.ne == 0 && corners.sw == 0 && corners.se == 0;
    if zero_corners {
        paint_vertical_ramp(ui, target, |y| {
            let t_alpha = ((y - target.top()) / target.height().max(1.0)).clamp(0.0, 1.0);
            let alpha = lerp_alpha(alpha_top, alpha_bottom, smoothstep(t_alpha));
            let base = if on_wallpaper {
                let t = ((y - full.top()) / full.height().max(1.0)).clamp(0.0, 1.0);
                theme::blend(theme::blend(w_top, w_bottom, t), overlay_rgb(), overlay)
            } else {
                card_rgb
            };
            with_alpha(base, alpha)
        });
        return;
    }
    let step = 2.0_f32;
    let mut y = target.top();
    while y < target.bottom() {
        let dy = y - target.top();
        let dy_bottom = (target.bottom() - y - step).max(0.0);
        let inset_left =
            edge_inset(corners.nw as f32, dy).max(edge_inset(corners.sw as f32, dy_bottom));
        let inset_right =
            edge_inset(corners.ne as f32, dy).max(edge_inset(corners.se as f32, dy_bottom));
        let t_alpha = ((y - target.top()) / target.height().max(1.0)).clamp(0.0, 1.0);
        let alpha = lerp_alpha(alpha_top, alpha_bottom, smoothstep(t_alpha));
        let base = if on_wallpaper {
            let t = ((y - full.top()) / full.height().max(1.0)).clamp(0.0, 1.0);
            theme::blend(theme::blend(w_top, w_bottom, t), overlay_rgb(), overlay)
        } else {
            card_rgb
        };
        let strip = Rect::from_min_max(
            Pos2::new(target.left() + inset_left, y),
            Pos2::new(
                target.right() - inset_right,
                (y + step).min(target.bottom()),
            ),
        );
        if strip.width() > 0.0 {
            ui.painter()
                .rect_filled(strip, 0.0, with_alpha(base, alpha));
        }
        y += step;
    }
}

/// 背景类型 → 页头渐隐带用的（上, 下）色。
///
/// 图案背景的观感由底层填充决定（图案本身是半透明白描边），所以取填充端点；
/// 图片壁纸走「重放同一张贴图」的路径，这里只给「原图还没下载完」时兜底用的底色。
fn fill_endpoints(kind: &BackgroundKind) -> (Color32, Color32) {
    let colored = |rgb: Rgb| Color32::from(rgb);
    match kind.fill() {
        Some(BackgroundFill::Solid(rgb)) => (colored(*rgb), colored(*rgb)),
        Some(BackgroundFill::Gradient {
            top,
            bottom,
            rotation: _,
        }) => (colored(*top), colored(*bottom)),
        Some(BackgroundFill::Freeform(colors)) => {
            let first = colors.first().copied().unwrap_or_else(Rgb::transparent);
            (colored(first), colored(first))
        }
        _ => (theme::detail_bg(), theme::detail_bg()),
    }
}

/// 圆角收边量：dy 是离这条边的距离，半径 r 的圆弧在该行的水平内缩。
fn edge_inset(radius: f32, dy: f32) -> f32 {
    if radius <= 0.0 || dy >= radius {
        return 0.0;
    }
    let d = (radius - dy).max(0.0);
    radius - (radius * radius - d * d).max(0.0).sqrt()
}

/// 背景渐变贴图：1×N 的竖直 ramp，按两端颜色缓存在 ctx 里。
///
/// 为什么不用裸 mesh：mesh 的边界是硬边，圆角处会露出锯齿；`RectShape` + `Brush`
/// 走的是 epaint 的圆角路径（feather 抗锯齿），和 `rect_filled` 的圆角逐像素一致。
/// 只依赖 y 的线性渐变用 64 行足够——双线性采样对线性函数是精确的。
fn gradient_ramp(ctx: &egui::Context, c0: Color32, c1: Color32, alpha: u8) -> egui::TextureHandle {
    let id = egui::Id::unique(("backdrop_ramp", c0.to_array(), c1.to_array(), alpha));
    if let Some(tex) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return tex;
    }
    const N: usize = 64;
    let mut rgba = Vec::with_capacity(N * 4);
    for i in 0..N {
        let t = i as f32 / (N - 1) as f32;
        let [r, g, b, a] = with_alpha(theme::blend(c0, c1, t), alpha).to_srgba_unmultiplied();
        rgba.extend_from_slice(&[r, g, b, a]);
    }
    let tex = ctx.load_texture(
        "backdrop-ramp",
        egui::ColorImage::from_rgba_unmultiplied([1, N], &rgba),
        egui::TextureOptions::LINEAR,
    );
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    tex
}

/// 圆角矩形 + 纵向线性渐变：把 ramp 贴图作为 `Brush` 铺进圆角矩形。
///
/// `full` 是「t=0..1 对应的整段高度」：卡片自己传 rect；页头遮罩传整张卡片，
/// 这样遮罩取到的颜色和它盖住的那一行背景严格同色。
/// 图片壁纸接进来时只需要把贴图换成照片、uv 换成卡片内的同一段 uv。
fn paint_rounded_gradient(
    painter: &Painter,
    rect: Rect,
    corners: CornerRadius,
    full: Rect,
    c0: Color32,
    c1: Color32,
    alpha: u8,
) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 || full.height() <= 0.0 || alpha == 0 {
        return;
    }
    let tex = gradient_ramp(painter.ctx(), c0, c1, alpha);
    let v = |y: f32| ((y - full.top()) / full.height().max(1.0)).clamp(0.0, 1.0);
    let uv = Rect::from_min_max(
        Pos2::new(0.0, v(rect.top())),
        Pos2::new(1.0, v(rect.bottom())),
    );
    let mut shape = egui::epaint::RectShape::new(
        rect,
        corners,
        Color32::WHITE,
        egui::Stroke::NONE,
        egui::StrokeKind::Inside,
    );
    shape.brush = Some(Arc::new(egui::epaint::Brush {
        fill_texture_id: tex.id(),
        uv,
    }));
    painter.add(shape);
}

// ── 图片壁纸 ────────────────────────────────────────────────

/// 取缓存里的壁纸贴图；没解码完就返回 None（后台线程解码，不卡 UI 线程）。
///
/// 大图在 debug 构建下解码 + 缩放要好几秒，绝对不能同步做在首帧里；
/// App 每 200ms 会请求一次重绘，解码线程完成时再主动 request_repaint 一次。
///
/// 模糊在上传前做进像素里，页头遮罩/渐隐带重放同一张贴图时绝对不会出现
/// 「背景糊、页头清晰」的错位。
///
/// 解码槽按「路径」串行、贴图按「(路径, 模糊值)」缓存（有上限）：同一张图在同一帧里
/// 会被不同模糊值请求两次（背景要 blur=N，设置页「已选择」缩略图要原图 blur=0），
/// 两路都要能各自落地；解码结果按路径收，不能只收「等于当前值」的那次。
fn image_texture(
    ctx: &egui::Context,
    path: Option<&std::path::Path>,
    blur: u8,
) -> Option<egui::TextureHandle> {
    let path = path?;
    if let Some(tex) = cached_texture(path, blur) {
        return Some(tex);
    }
    // 启动/开屏（含退场遮罩）阶段不碰大图：解码和首帧贴图上传都很重，等主界面真正可见再做
    if !wallpaper_ready() {
        return last_texture(path);
    }

    // ① 先把这张图**已经解完**的那次收掉，不管它的模糊值还是不是当前值。
    //
    // 解码跑完之后，如果只认「模糊值 == 当前值」才收，这个槽就会永远留在表里 —— 后面
    // 「同一张图已有解码在飞」那一步直接短路，这张图再也起不了解码。表现就是：
    // 0 px 靠缓存还能切回清晰，其它档位拖过去一点反应都没有。
    if let Some((decoded_blur, result)) = take_finished(path) {
        match result {
            Ok(img) => {
                // 过时的模糊值只在新图还没有任何贴图可垫时上传：拖一次滑条要跑十几趟解码，
                // 每趟都传一张 2560 大图（≈14 MB 显存）就是几百 MB。
                if decoded_blur == blur || last_texture(path).is_none() {
                    let tex =
                        ctx.load_texture("wallpaper-image", img, egui::TextureOptions::LINEAR);
                    store_texture(path, decoded_blur, tex);
                }
            }
            Err(e) => eprintln!("[wallpaper] 解码图片失败 {path:?}: {e}"),
        }
        if let Some(tex) = cached_texture(path, blur) {
            return Some(tex);
        }
    }

    // ①½ 原图已经解码在内存里（BASE_IMAGE 命中同一路径）：不再排后台、不拿别的模糊值垫底，
    //     当帧直接生成并上传，避免先显示上一张（常是模糊版）贴图、等后台跑完才换成高清。
    let base_ready = BASE_IMAGE
        .get()
        .and_then(|slot| slot.try_lock().ok())
        .is_some_and(|guard| guard.as_ref().is_some_and(|base| base.path == path));
    if base_ready {
        match decode_image(path, blur) {
            Ok(img) => {
                let tex = ctx.load_texture("wallpaper-image", img, egui::TextureOptions::LINEAR);
                store_texture(path, blur, tex.clone());
                return Some(tex);
            }
            Err(e) => eprintln!("[wallpaper] 解码图片失败 {path:?}: {e}"),
        }
    }

    // ② 同一张图同时只跑一次解码；在飞期间先用上一张贴图垫着，别闪回底色。
    //    同一帧里背景要 blur=N、设置页「已选择」缩略图要原图 blur=0，两路各占各的槽。
    let mut guard = IMAGE_LOAD
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .ok()?;
    if guard.iter().any(|pending| pending.path == path) {
        return last_texture(path);
    }
    // 兜底：换壁纸留下的、再也不会被请求的解码槽，别让它们无限堆积
    if guard.len() >= MAX_PENDING_IMAGES {
        guard.remove(0);
    }
    guard.push(spawn_decode(path.to_path_buf(), blur, ctx.clone()));
    drop(guard);
    last_texture(path)
}

/// 取走这张图**已经解完**的那次解码（任意模糊值）；还没解完就返回 None。
///
/// 必须按路径收、不能按「(路径, 当前模糊值)」收：拖滑条时数值每帧都在变，中间值那次
/// 解码永远等不到「再次被请求」，槽位就一直占着，把这张图后续的解码全部挡掉。
fn take_finished(path: &std::path::Path) -> Option<(u8, Result<egui::ColorImage, String>)> {
    let mut guard = IMAGE_LOAD
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .ok()?;
    let mut index = 0;
    while index < guard.len() {
        if guard[index].path != path {
            index += 1;
            continue;
        }
        match guard[index].rx.try_recv() {
            Ok(result) => {
                let pending = guard.remove(index);
                return Some((pending.blur, result));
            }
            // 还在解：留着，下一帧再来收
            Err(mpsc::TryRecvError::Empty) => index += 1,
            Err(mpsc::TryRecvError::Disconnected) => {
                let pending = guard.remove(index);
                return Some((pending.blur, Err("解码线程退出".into())));
            }
        }
    }
    None
}

/// 视频壁纸支持的扩展名：mp4/m4v/mov 走 mov 解封装，mkv/webm 交给 Media Foundation
/// 或 FFmpeg（matroska/webm）。AV1 常常以 mkv/webm 分发，所以不能只认 mp4。
pub const VIDEO_EXTS: &[&str] = &["mp4", "m4v", "mov", "webm", "mkv"];

/// 扩展名是不是视频壁纸支持的容器。
pub fn is_video_path(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| VIDEO_EXTS.iter().any(|known| e.eq_ignore_ascii_case(known)))
        .unwrap_or(false)
}

/// 当前壁纸对应的贴图（图片 / 视频帧）。
fn media_texture(ctx: &egui::Context, settings: &Settings) -> Option<egui::TextureHandle> {
    if settings.wallpaper == Wallpaper::Video {
        video_texture(ctx, settings.wallpaper_video.as_deref())
    } else {
        image_texture(
            ctx,
            settings.wallpaper_image.as_deref(),
            settings.appearance_extra.wallpaper_blur,
        )
    }
}

/// 画某张图片/视频的缩略（设置页「已选择」的预览用，和壁纸同一套 cover/圆角逻辑）。
pub fn paint_image_path(ui: &Ui, rect: Rect, corners: CornerRadius, path: &std::path::Path) {
    // 缩略图看的是原图（模糊是铺满背景时的观感，不是文件本身）
    let tex = if is_video_path(path) {
        video_texture(ui.ctx(), Some(path))
    } else {
        image_texture(ui.ctx(), Some(path), 0)
    };
    match tex {
        Some(tex) => paint_image(ui.painter(), rect, corners, &tex, 0xff),
        None => {
            ui.painter().rect_filled(rect, corners, theme::detail_bg());
        }
    }
}

#[cfg(windows)]
struct VideoState {
    path: std::path::PathBuf,
    player: video_wallpaper::Player,
    tex: Option<egui::TextureHandle>,
}

/// 每帧调用：不是视频壁纸就把播放器停掉（Drop 里置 stop 标志，解码线程自己退出），
/// 否则切到设置页/换回纯色壁纸后后台还在 25fps 解码 + 请求重绘。
#[cfg(windows)]
pub fn sync_video(settings: &Settings) {
    if settings.wallpaper == Wallpaper::Video {
        return;
    }
    if let Some(slot) = VIDEO.get() {
        if let Ok(mut guard) = slot.lock() {
            *guard = None;
        }
    }
}

/// 非 Windows 构建没有视频后端，`sync_video` 没有需要停掉的解码线程。
#[cfg(not(windows))]
pub fn sync_video(_settings: &Settings) {}

#[cfg(windows)]
static VIDEO: OnceLock<Mutex<Option<VideoState>>> = OnceLock::new();

#[cfg(windows)]
fn spawn_player(
    path: &std::path::Path,
    ctx: &egui::Context,
    backend: video_wallpaper::Backend,
) -> Option<VideoState> {
    video_wallpaper::start(path, ctx.clone(), backend).map(|player| VideoState {
        path: path.to_path_buf(),
        player,
        tex: None,
    })
}

/// Media Foundation 与进程内 FFmpeg 兜底都起不来时提示一次，避免「选了视频壁纸却没反应」。
#[cfg(windows)]
fn warn_video_decode_failed() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static WARNED: AtomicBool = AtomicBool::new(false);
    if WARNED.swap(true, Ordering::Relaxed) {
        return;
    }
    crate::ui::components::toast::warning("这个视频无法解码为壁纸，已退回纯色背景");
}

/// 非 Windows 没有视频解码后端：视频壁纸自动退回图片/纯色。
#[cfg(not(windows))]
fn video_texture(
    _ctx: &egui::Context,
    _path: Option<&std::path::Path>,
) -> Option<egui::TextureHandle> {
    None
}

/// 取视频壁纸的当前帧纹理：后台线程解一帧、UI 线程上传一帧，多余的帧丢掉。
///
/// 先走 Media Foundation（系统解码器，硬解优先）；它打不开时收到 `Failed`，
/// 自动换成进程内 FFmpeg 兜底再试一次。
#[cfg(windows)]
fn video_texture(
    ctx: &egui::Context,
    path: Option<&std::path::Path>,
) -> Option<egui::TextureHandle> {
    use video_wallpaper::{Backend, VideoMsg};

    let path = path?;
    let mut guard = VIDEO.get_or_init(|| Mutex::new(None)).lock().ok()?;
    if guard.as_ref().map(|s| s.path != path).unwrap_or(true) {
        *guard = spawn_player(path, ctx, Backend::MediaFoundation);
    }

    let mut newest = None;
    let mut failed = false;
    if let Some(state) = guard.as_mut() {
        while let Ok(msg) = state.player.rx.try_recv() {
            match msg {
                VideoMsg::Frame(frame) => newest = Some(frame),
                VideoMsg::Failed => failed = true,
            }
        }
    }
    if failed {
        let was_mf = guard.as_ref().map(|s| s.player.backend) == Some(Backend::MediaFoundation);
        *guard = if was_mf {
            match spawn_player(path, ctx, Backend::Ffmpeg) {
                Some(state) => Some(state),
                None => {
                    warn_video_decode_failed();
                    None
                }
            }
        } else {
            None
        };
        return None;
    }

    let state = guard.as_mut()?;
    if let Some(frame) = newest {
        let size = [frame.width(), frame.height()];
        match state.tex.as_mut() {
            Some(tex) if tex.resolution() == size => tex.set(frame, egui::TextureOptions::LINEAR),
            _ => {
                state.tex =
                    Some(ctx.load_texture("wallpaper-video", frame, egui::TextureOptions::LINEAR));
            }
        }
    }
    state.tex.clone()
}

struct PendingImage {
    path: PathBuf,
    blur: u8,
    rx: mpsc::Receiver<Result<egui::ColorImage, String>>,
}

/// 正在后台解码的壁纸：按 (路径, 模糊值) 各占一个槽，同一张图同时只跑一次解码。
static IMAGE_LOAD: OnceLock<Mutex<Vec<PendingImage>>> = OnceLock::new();

/// 同时在飞的解码上限：正常情况下只有「背景 + 缩略图」两路，给点余量就够了。
const MAX_PENDING_IMAGES: usize = 4;

/// 解码好的原图（长边 ≤ 2560）：只跟路径走，模糊值变化不用重读磁盘。
struct BaseImage {
    path: PathBuf,
    img: Arc<image::RgbaImage>,
}

static BASE_IMAGE: OnceLock<Mutex<Option<BaseImage>>> = OnceLock::new();

/// 已上传的壁纸贴图。**每张图只留有限的几张**（原图 + 当前模糊值 + 上一张垫底），
/// 不能按 (路径, 模糊值) 无限缓存：拖一次滑条就停十几个模糊值，每个 2560 大图 ≈ 14 MB。
struct WallpaperTex {
    path: PathBuf,
    blur: u8,
    tex: egui::TextureHandle,
}

static TEXS: OnceLock<Mutex<Vec<WallpaperTex>>> = OnceLock::new();

/// 每张图最多留几张模糊贴图：当前值 + 上一张（切值时垫底）。
const MAX_BLURRED_TEX_PER_PATH: usize = 2;
/// 全局上限：一路换壁纸也不会把显存攒满。
const MAX_CACHED_TEX: usize = 8;

/// 开屏（含退场遮罩）没结束时是 false；由 App 每帧同步。
static WALLPAPER_READY: AtomicBool = AtomicBool::new(false);

/// 是否允许开始解码/上传壁纸贴图。
///
/// 启动阶段（开屏、登录、圆形遮罩退场）都在后台线程解大图 + 主线程上传，
/// 会让「窗口已经出来」的那几帧明显发顿；等主界面真正露出来再放行。
pub fn set_ready(ready: bool) {
    WALLPAPER_READY.store(ready, Ordering::Relaxed);
}

fn wallpaper_ready() -> bool {
    WALLPAPER_READY.load(Ordering::Relaxed)
}

fn tex_cache() -> &'static Mutex<Vec<WallpaperTex>> {
    TEXS.get_or_init(|| Mutex::new(Vec::new()))
}

/// (路径, 模糊值) 精确命中：只有它才算「不用再解」。
fn cached_texture(path: &std::path::Path, blur: u8) -> Option<egui::TextureHandle> {
    let guard = tex_cache().lock().ok()?;
    guard
        .iter()
        .rev()
        .find(|entry| entry.path == path && entry.blur == blur)
        .map(|entry| entry.tex.clone())
}

/// 同一张图最近一次的贴图（模糊值切换/重解码期间当占位）。
fn last_texture(path: &std::path::Path) -> Option<egui::TextureHandle> {
    let guard = tex_cache().lock().ok()?;
    guard
        .iter()
        .rev()
        .find(|entry| entry.path == path)
        .map(|entry| entry.tex.clone())
}

/// 上传好的贴图入缓存；同 (路径, 模糊值) 只留一张，并且**原图（blur = 0）永不淘汰**：
/// 设置页「已选择」缩略图每帧都在要 blur = 0，把它挤掉就会和壁纸互相插队重解。
fn store_texture(path: &std::path::Path, blur: u8, tex: egui::TextureHandle) {
    let Ok(mut guard) = tex_cache().lock() else {
        return;
    };
    guard.retain(|entry| !(entry.path == path && entry.blur == blur));
    guard.push(WallpaperTex {
        path: path.to_path_buf(),
        blur,
        tex,
    });

    // 同一张图：模糊贴图只留最近 MAX_BLURRED_TEX_PER_PATH 张（Drop 时释放显存）
    let mut blurred = 0;
    let mut drop_flags = vec![false; guard.len()];
    for index in (0..guard.len()).rev() {
        if guard[index].path == path && guard[index].blur != 0 {
            blurred += 1;
            if blurred > MAX_BLURRED_TEX_PER_PATH {
                drop_flags[index] = true;
            }
        }
    }
    // 全局兜底：超上限时优先丢最旧的模糊贴图（blur = 0 不动）
    loop {
        let live = guard.len() - drop_flags.iter().filter(|flag| **flag).count();
        if live <= MAX_CACHED_TEX {
            break;
        }
        let victim = (0..guard.len()).find(|index| !drop_flags[*index] && guard[*index].blur != 0);
        match victim {
            Some(index) => drop_flags[index] = true,
            None => break,
        }
    }
    let mut index = 0;
    guard.retain(|_| {
        let keep = !drop_flags[index];
        index += 1;
        keep
    });
}

fn spawn_decode(path: PathBuf, blur: u8, ctx: egui::Context) -> PendingImage {
    let (tx, rx) = mpsc::channel();
    let thread_path = path.clone();
    std::thread::spawn(move || {
        let _ = tx.send(decode_image(&thread_path, blur));
        ctx.request_repaint();
    });
    PendingImage { path, blur, rx }
}

/// 解码原图（按路径缓存）：模糊值变化只重新做模糊，不重新读盘/缩放大图。
fn base_image(path: &std::path::Path) -> Result<Arc<image::RgbaImage>, String> {
    let mut guard = BASE_IMAGE
        .get_or_init(|| Mutex::new(None))
        .lock()
        .map_err(|_| "壁纸缓存锁中毒".to_owned())?;
    if let Some(base) = guard.as_ref() {
        if base.path == path {
            return Ok(base.img.clone());
        }
    }
    let img = Arc::new(decode_base(path)?);
    *guard = Some(BaseImage {
        path: path.to_path_buf(),
        img: img.clone(),
    });
    Ok(img)
}

/// 解码 + 按长边 2560 缩放（壁纸铺在内容区上，再大也看不出来）。
fn decode_base(path: &std::path::Path) -> Result<image::RgbaImage, String> {
    // 按内容嗅探格式，不信扩展名：用户给的这张就是「.png 后缀的 JPEG」
    let img = image::ImageReader::open(path)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| e.to_string())?
        .to_rgba8();
    let (w, h) = (img.width(), img.height());
    let scale = (2560.0 / w.max(h) as f32).min(1.0);
    let (tw, th) = (
        ((w as f32 * scale).round() as u32).max(1),
        ((h as f32 * scale).round() as u32).max(1),
    );
    Ok(if (tw, th) == (w, h) {
        img
    } else {
        image::imageops::resize(&img, tw, th, image::imageops::FilterType::Triangle)
    })
}

/// 模糊壁纸：先缩到当前半径需要的分辨率，再做一次 stack blur。
///
/// `fast_blur` 是三次 box 近似高斯（O(像素)，比真高斯快一个量级）；sigma 按
/// 「屏幕像素 → 贴图像素」的缩放折算，所以设置里的 24px 在窗口里看着就是 24px。
///
/// 分辨率不能一律砍到 1280：贴图上的 sigma 折算下来不到 1 像素时前几档（1~4 px）
/// 会被降采样直接抹平，滑条看起来就是「只有开和关」。大半径才按 TARGET_LONG 降，
/// 小半径保留原图分辨率，1 px 就是真的 1 px。
fn blur_image(src: &image::RgbaImage, blur: u8) -> image::RgbaImage {
    let (w, h) = src.dimensions();
    let long = w.max(h) as f32;
    let blur = blur.max(1) as f32;
    let need = blur_target_long(long, blur as u8);
    let scale = (need / long).min(1.0);
    let (tw, th) = (
        ((w as f32 * scale).round() as u32).max(1),
        ((h as f32 * scale).round() as u32).max(1),
    );
    let small = if (tw, th) == (w, h) {
        src.clone()
    } else {
        image::imageops::resize(src, tw, th, image::imageops::FilterType::Triangle)
    };
    image::imageops::fast_blur(&small, (blur * scale).max(0.6))
}

/// 模糊贴图的采样长边：小半径保留接近原图的分辨率，大半径才降到 [BLUR_TARGET_LONG]。
///
/// 全部砍到 1280 会让贴图上的 sigma 折算成不到 1 像素，前几档（1~4 px）被降采样
/// 直接抹平 —— 那就是用户说的「模糊只有开和关」。这里保证 sigma 至少 [BLUR_MIN_SIGMA]
/// 个贴图像素；[BLUR_TARGET_LONG] 只是大半径时的性能上限。
fn blur_target_long(long: f32, blur: u8) -> f32 {
    let blur = blur.max(1) as f32;
    (BLUR_MIN_SIGMA * long / blur)
        .max(BLUR_TARGET_LONG)
        .min(long)
}

/// 大半径时模糊贴图不需要原始分辨率（debug 构建下 1600 长边要 1s 左右）。
const BLUR_TARGET_LONG: f32 = 1280.0;
/// 贴图上 sigma 至少要有这么多像素，否则这一档模糊会被降采样吃掉。
const BLUR_MIN_SIGMA: f32 = 1.5;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_blur_keeps_full_resolution() {
        // 1 px 必须留在原图分辨率上，否则被降采样抹平，滑条前几档糊成一片。
        assert_eq!(blur_target_long(2560.0, 1), 2560.0);
        assert_eq!(blur_target_long(4000.0, 1), 4000.0);
    }

    #[test]
    fn big_blur_drops_to_target_long() {
        assert_eq!(blur_target_long(2560.0, 24), 1280.0);
        assert_eq!(blur_target_long(4000.0, 30), 1280.0);
    }

    #[test]
    fn never_upscales_small_images() {
        assert_eq!(blur_target_long(800.0, 1), 800.0);
        assert_eq!(blur_target_long(800.0, 24), 800.0);
    }

    #[test]
    fn target_is_monotonic_with_blur() {
        let mut prev = f32::MAX;
        for blur in 1..=24u8 {
            let target = blur_target_long(2560.0, blur);
            assert!(
                target <= prev + 0.001,
                "blur={blur} target={target} prev={prev}"
            );
            prev = target;
        }
    }

    #[test]
    fn cover_fade_replays_wallpaper_only_when_fullscreen_is_on() {
        let full = Rect::from_min_max(Pos2::ZERO, Pos2::new(400.0, 800.0));
        let target = Rect::from_min_max(Pos2::ZERO, Pos2::new(400.0, 100.0));
        let content_bg = Color32::from_rgb(10, 20, 30);
        let render = |fullscreen: bool| -> egui::FullOutput {
            let ctx = egui::Context::default();
            let mut settings = Settings::default();
            settings.wallpaper = Wallpaper::GradientBlue;
            settings.wallpaper_fullscreen = fullscreen;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(full),
                    ..Default::default()
                },
                |ui| {
                    paint_cover(CoverArgs {
                        ui,
                        full,
                        target,
                        corners: CornerRadius::ZERO,
                        settings: &settings,
                        content_bg,
                        alpha_top: 0xff,
                        alpha_bottom: 0xff,
                    });
                },
            );
            output.textures_delta.clear();
            output
        };

        let off = render(false);
        assert!(
            off.shapes.iter().any(|clipped| {
                matches!(
                    &clipped.shape,
                    egui::Shape::Rect(rect) if rect.rect == target && rect.fill == content_bg
                ) && clipped.clip_rect.contains_rect(target)
            }),
            "未开启全屏壁纸时，页头遮罩必须重放内容底色"
        );

        let on = render(true);
        assert!(
            on.shapes.iter().any(|clipped| {
                matches!(
                    &clipped.shape,
                    egui::Shape::Rect(rect) if rect.rect == target && rect.brush.is_some()
                )
            }),
            "开启全屏壁纸时，页头遮罩仍要重放同一段渐变壁纸"
        );
    }
}

/// 解码 + 可选模糊 → egui 贴图数据（全程在后台线程）。
fn decode_image(path: &std::path::Path, blur: u8) -> Result<egui::ColorImage, String> {
    let base = base_image(path)?;
    let img = if blur == 0 {
        (*base).clone()
    } else {
        blur_image(&base, blur)
    };
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        [img.width() as usize, img.height() as usize],
        img.as_raw(),
    ))
}

/// 图片按 cover 铺满 dst 时，用到的图片 uv 子矩形（居中裁切）。
fn cover_uv(dst: Rect, img: Vec2) -> Rect {
    if dst.width() <= 0.0 || dst.height() <= 0.0 || img.x <= 0.0 || img.y <= 0.0 {
        return Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    }
    let s = (dst.width() / img.x).max(dst.height() / img.y);
    let vis = Vec2::new(dst.width() / s, dst.height() / s);
    let u0 = (img.x - vis.x) * 0.5 / img.x;
    let v0 = (img.y - vis.y) * 0.5 / img.y;
    Rect::from_min_max(
        Pos2::new(u0, v0),
        Pos2::new(u0 + vis.x / img.x, v0 + vis.y / img.y),
    )
}

/// 媒体壁纸铺满卡片：向外扩 1px 再画。
///
/// 卡片底色（白）是先铺的，媒体贴图自己的圆角抗锯齿边会和那层白混在一起，
/// 深色/彩色壁纸下圆角就会有一圈**白边**（左上角最明显）。把媒体外扩 1px
/// 并同步 +1 圆角半径，抗锯齿边就落到卡片白底外面，直接和窗口底色混合，
/// 白圈消失；1px 的溢出落在卡片四周的留白里，看不出来。
/// 页头遮罩里的那层壁纸遮罩（媒体分支专用，见 `paint_cover`）。
///
/// 卡片是「媒体 + 白色遮罩(opacity%)」；遮罩层只重放媒体，页头/渐隐带就会比周围更艳。
/// 把这层白按 mask alpha 再叠一次，两块颜色才对得上（alpha 全满时数学上严格相等）。
fn paint_cover_tint(
    ui: &Ui,
    target: Rect,
    corners: CornerRadius,
    alpha_top: u8,
    alpha_bottom: u8,
    opacity: u8,
) {
    let o = opacity.min(100) as f32 / 100.0;
    if o <= 0.0 || (alpha_top == 0 && alpha_bottom == 0) {
        return;
    }
    let tint = overlay_rgb();
    if alpha_top == alpha_bottom {
        let a = (alpha_top as f32 * o).round() as u8;
        if a > 0 {
            ui.painter()
                .rect_filled(target, corners, with_alpha(tint, a));
        }
        return;
    }
    paint_vertical_ramp(ui, target, |y| {
        let t = ((y - target.top()) / target.height().max(1.0)).clamp(0.0, 1.0);
        let a = (lerp_alpha(alpha_top, alpha_bottom, smoothstep(t)) as f32 * o).round() as u8;
        with_alpha(tint, a)
    });
}

/// 颜色/alpha 只随 y 变的竖直渐变条带：**一条 mesh**，不是逐条 rect。
///
/// 逐条 `rect_filled` 每条边缘都会 feather（抗锯齿），相邻两条之间留下一道半透明缝，
/// 在页头下沿的渐隐带上就看成一条条横的虚线。mesh 的三角形共用顶点，没有缝。
fn paint_vertical_ramp(ui: &Ui, target: Rect, color_at: impl Fn(f32) -> Color32) {
    if target.height() <= 0.0 || target.width() <= 0.0 {
        return;
    }
    let step = 2.0_f32;
    let mut mesh = egui::epaint::Mesh::default();
    let mut y = target.top();
    while y < target.bottom() {
        let y1 = (y + step).min(target.bottom());
        let c0 = color_at(y);
        let c1 = color_at(y1);
        let i = mesh.vertices.len() as u32;
        mesh.colored_vertex(Pos2::new(target.left(), y), c0);
        mesh.colored_vertex(Pos2::new(target.right(), y), c0);
        mesh.colored_vertex(Pos2::new(target.left(), y1), c1);
        mesh.colored_vertex(Pos2::new(target.right(), y1), c1);
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 1, i + 3, i + 2);
        y = y1;
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}

fn paint_media(
    painter: &Painter,
    rect: Rect,
    corners: CornerRadius,
    tex: &egui::TextureHandle,
    overlay: u8,
    bleed: f32,
) {
    let r = rect.expand(bleed);
    let c = |v: u8| (v as f32 + bleed).round() as u8;
    let corners = CornerRadius {
        nw: c(corners.nw),
        ne: c(corners.ne),
        sw: c(corners.sw),
        se: c(corners.se),
    };
    paint_image(painter, r, corners, tex, 0xff);
    paint_overlay(painter, r, corners, overlay);
}

/// 把图片铺进一个圆角矩形（RectShape + Brush：圆角是抗锯齿的）。
fn paint_image(
    painter: &Painter,
    rect: Rect,
    corners: CornerRadius,
    tex: &egui::TextureHandle,
    alpha: u8,
) {
    if alpha == 0 {
        return;
    }
    let mut shape = egui::epaint::RectShape::new(
        rect,
        corners,
        Color32::from_white_alpha(alpha),
        egui::Stroke::NONE,
        egui::StrokeKind::Inside,
    );
    shape.brush = Some(Arc::new(egui::epaint::Brush {
        fill_texture_id: tex.id(),
        uv: cover_uv(rect, tex.resolution_vec2()),
    }));
    painter.add(shape);
}

/// 图片壁纸版的页头遮罩/渐隐带：重放同一张贴图。
///
/// 恒定 alpha 走圆角矩形（抗锯齿、和卡片逐像素一致）；渐变段逐条 2pt 四边形，
/// 顶点 alpha 走 smoothstep —— 贴图本身不缓存第二份，所以照片怎么变遮罩都跟得上。
fn paint_cover_image(
    ui: &Ui,
    full: Rect,
    target: Rect,
    corners: CornerRadius,
    tex: &egui::TextureHandle,
    alpha_top: u8,
    alpha_bottom: u8,
    overlay_opacity: u8,
) {
    // 媒体层要先按「壁纸遮罩」折算 alpha，再让 `paint_cover_tint` 叠那层白，
    // 两次 src-over 合起来才严格等于「卡片色 × mask alpha」：
    //   a_media = α(1-o)/(1-oα)，a_white = oα
    // 直接用 α 画媒体的话，渐隐带会比卡片暗一档（实际 184 vs 194）。
    let o = overlay_opacity.min(100) as f32 / 100.0;
    let media_alpha = |alpha: u8| -> u8 {
        let a = alpha as f32 / 255.0;
        if a <= 0.0 {
            0
        } else {
            (a * (1.0 - o) / (1.0 - o * a) * 255.0)
                .round()
                .clamp(0.0, 255.0) as u8
        }
    };
    if target.width() <= 0.0
        || target.height() <= 0.0
        || full.width() <= 0.0
        || full.height() <= 0.0
    {
        return;
    }
    let base = cover_uv(full, tex.resolution_vec2());
    let u =
        |x: f32| base.left() + base.width() * ((x - full.left()) / full.width()).clamp(0.0, 1.0);
    let v =
        |y: f32| base.top() + base.height() * ((y - full.top()) / full.height()).clamp(0.0, 1.0);

    if alpha_top == alpha_bottom {
        if alpha_top == 0 {
            return;
        }
        let mut shape = egui::epaint::RectShape::new(
            target,
            corners,
            Color32::from_white_alpha(media_alpha(alpha_top)),
            egui::Stroke::NONE,
            egui::StrokeKind::Inside,
        );
        shape.brush = Some(Arc::new(egui::epaint::Brush {
            fill_texture_id: tex.id(),
            uv: Rect::from_min_max(
                Pos2::new(u(target.left()), v(target.top())),
                Pos2::new(u(target.right()), v(target.bottom())),
            ),
        }));
        ui.painter().add(shape);
        return;
    }

    let step = 2.0_f32;
    let mut mesh = egui::epaint::Mesh::default();
    mesh.texture_id = tex.id();
    let mut y = target.top();
    while y < target.bottom() {
        let y1 = (y + step).min(target.bottom());
        let t0 = ((y - target.top()) / target.height().max(1.0)).clamp(0.0, 1.0);
        let t1 = ((y1 - target.top()) / target.height().max(1.0)).clamp(0.0, 1.0);
        let a0 = Color32::from_white_alpha(media_alpha(lerp_alpha(
            alpha_top,
            alpha_bottom,
            smoothstep(t0),
        )));
        let a1 = Color32::from_white_alpha(media_alpha(lerp_alpha(
            alpha_top,
            alpha_bottom,
            smoothstep(t1),
        )));
        let (ul, ur) = (u(target.left()), u(target.right()));
        let i = mesh.vertices.len() as u32;
        mesh.vertices.push(egui::epaint::Vertex {
            pos: Pos2::new(target.left(), y),
            uv: Pos2::new(ul, v(y)),
            color: a0,
        });
        mesh.vertices.push(egui::epaint::Vertex {
            pos: Pos2::new(target.right(), y),
            uv: Pos2::new(ur, v(y)),
            color: a0,
        });
        mesh.vertices.push(egui::epaint::Vertex {
            pos: Pos2::new(target.left(), y1),
            uv: Pos2::new(ul, v(y1)),
            color: a1,
        });
        mesh.vertices.push(egui::epaint::Vertex {
            pos: Pos2::new(target.right(), y1),
            uv: Pos2::new(ur, v(y1)),
            color: a1,
        });
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 1, i + 3, i + 2);
        y = y1;
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// 垂直渐变 + 圆角（颜色只跟 y 有关）。
fn paint_gradient(
    painter: &Painter,
    rect: Rect,
    corners: CornerRadius,
    top: Color32,
    bottom: Color32,
) {
    paint_rounded_gradient(painter, rect, corners, rect, top, bottom, 255);
}
