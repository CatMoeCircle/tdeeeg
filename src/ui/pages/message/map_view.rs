//! 真实地图显示：`getMapThumbnailFile` 的请求 / 缓存 / 绘制，富文本地图块与位置消息共用。
//!
//! 规格：**请求参数 / 定位针**按 TDLib 语义；**显示尺寸**铺满内容列（地图铺满
//! 内容列，不锁宽度）；**打开链接**按产品要求统一成微软 Bing 地图（见下面「
//! 有意差异」）。
//!
//! | 行为 | 本模块 |
//! |---|---|
//! | 请求 | `getMapThumbnailFile`；`zoom` 夹 `13..20`、宽高夹 `16..1024`、`scale` 取 `round(pixels_per_point)` 夹 `1..3` |
//! | 显示尺寸 | 地图块铺满内容列（不锁宽度、不居中）；照片 / 视频按固有宽高 → [`extent`] |
//! | 定位针 | 居中的装饰性水滴（与真实坐标无对应）；普通 / 地点是白点，实时位置是发送者头像 → [`PinKind`] |
//! | 无图时 | 占位底色，**没有**进度圈 / 角标 → [`placeholder`] |
//! | 绘制模式 | 消息侧可点击 → [`MapMode`]：[`show`] 交互 / [`show_static`] 只画底图（选址弹窗） |
//! | 点击 | 打开微软 Bing 地图的 `sp=point` 图钉链接 → [`open_in_maps`]（[`crate::data::maps`]） |
//!
//! **有意差异**：
//! - **不锁 320pt 宽度**：锁宽会在 460pt 宽的气泡里空出约 140pt 白边，
//!   所以地图铺满内容列。
//! - **打开微软 Bing 地图**：Microsoft Learn「Create a Custom Map URL」
//!   的 `sp=point.<lat>_<lon>[_<title>]` 能在指定坐标落图钉（见 [`crate::data::maps`]），
//!   而只带 `cp` 的链接只会把视野移到坐标、不画标记点。
//! - 坐标 `(0,0)` 是合法位置，不能当作“尚未初始化”吞掉；缩略图请求按
//!   `key → file_id` 缓存，并在失败后保留退避重试。
//! - 缩略图下载中显示占位底色 + 定位针（消息侧一样，但富文本侧还会多一个
//!   「Map」角标；富文本角标在本项目由 `rich::media` 负责，不在这里画）。
//!
//! 分工：
//! 1. 绘制时 [`show`] 查 `key → file_id` 缓存；没有就登记一条请求（按 key 去重 + 失败退避）；
//! 2. App 在 `app::ui_bridge` 里取走请求，按 `map_thumb:<key>` 作 `@extra` 发 TDLib；
//! 3. 响应（`file` / `error`）回来时 App 调 [`note`] / [`note_error`] 记下结果，
//!    `media_cache` 负责把已落盘的缩略图解码成贴图。

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, pos2, vec2, Color32, CornerRadius, CursorIcon, Rect, Response, Sense, Shape, Stroke,
    StrokeKind, Ui, Vec2,
};

use crate::store::models::AvatarPhoto;
use crate::theme;
use crate::ui::components::widgets;
use crate::ui::pages::message::media_cache::{self, LoadState};

/// 地图的**默认**宽高比（320:200 = 8:5），块没给宽高时用它算高度。
///
/// 这不是宽度上限：地图块会**铺满**内容列（不按固有宽度收窄、也不居中留白），
/// 只有照片 / 视频才按固有宽高收窄并居中。把地图锁在 320pt 会在更宽的气泡里
/// 留出大片空白。
pub const DEFAULT_ASPECT: f32 = 320.0 / 200.0;
/// 地图高度上限：铺满宽度后按宽高比算出的高度不能无限高（横图还好，竖图会吃掉整个视口）。
pub const MAX_H: f32 = 420.0;
/// 单列宽度下限：极窄容器里地图不能缩成一条线。
const MIN_W: f32 = 96.0;
/// 地图圆角档位。
///
/// 两处用法都是「8」：自绘描边时当 pt 用（`CornerRadius::same(8)`），
/// 交给 `media_cache` 烘焙圆角贴图时当**百分比**用（8% × 短边一半）。
/// 320 宽的地图上两者视觉一致（≈8px）；宽度变化时百分比那一路会略有出入，
/// 但描边那一路始终是 8pt，观感由它兜底。
pub const RADIUS: u8 = 8;
/// 地图缩略图请求的 zoom 范围（`getMapThumbnailFile` 的合法区间）。
const ZOOM_MIN: i32 = 13;
const ZOOM_MAX: i32 = 20;
/// 请求像素边长上限 / 下限（TDLib `getMapThumbnailFile` 的合法区间）。
const PX_MIN: i32 = 16;
const PX_MAX: i32 = 1024;
/// 请求失败后多久允许重试（永不重试，这里给一次机会）。
const RETRY_AFTER: Duration = Duration::from_secs(20);

/// 地图的绘制模式。
///
/// 消息气泡 / 富文本地图块是**交互块**（点击打开 Bing 地图，悬停有高亮）；
/// 「发送位置」弹窗里的选址地图只负责画底图 + 中心针，点击要留给拖动、
/// 也不该把用户甩到外部浏览器（V2：按钮 / 热区必须做它名字说的事）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MapMode {
    /// 消息 / 富文本：点击打开地图链接，悬停上色。
    Interactive,
    /// 选址弹窗：只画底图 + 中心针，不响应点击、不打开外部地图。
    Static,
}

/// 地图上的定位针（居中水滴）。
#[derive(Clone, Copy)]
pub enum PinKind<'a> {
    /// 普通位置 / 地点：水滴 + 白色实心圆点。
    Dot,
    /// 实时位置：水滴 + 发送者头像。
    Avatar(&'a AvatarPhoto),
}

/// 一条地图缩略图请求（App 侧据此发 `getMapThumbnailFile`）。
#[derive(Clone, Debug, PartialEq)]
pub struct MapRequest {
    /// 缓存的 key（同时也是 TDLib 请求 `@extra` 的后缀）。
    pub key: String,
    pub latitude: f64,
    pub longitude: f64,
    pub zoom: i32,
    /// 请求的像素宽高（**缩放前**，基准尺寸 = 当时的显示尺寸）。
    pub width: i32,
    pub height: i32,
    pub scale: i32,
    pub chat_id: i64,
}

/// 一帧地图的绘制结果。
pub struct Shown {
    /// 地图所占矩形（铺满可用宽度，高度按宽高比换算）。
    pub rect: Rect,
    /// 地图矩形上的交互响应（点击 / 悬停）。
    pub response: Response,
    pub state: LoadState,
    /// 是否画出了真实缩略图（false = 占位底色 / 网格底）。
    pub painted: bool,
    /// 请求失败且处在退避窗口内（[note_error] 之后）：调用方别再画加载圈，只留底图。
    pub failed: bool,
}

thread_local! {
    /// key → TDLib file id。
    static TILES: RefCell<HashMap<String, i32>> = RefCell::new(HashMap::new());
    /// key → 已在飞行中的请求时刻（去重 + 失败退避）。
    static REQUESTED: RefCell<HashMap<String, Instant>> = RefCell::new(HashMap::new());
    /// key → 判定失败的时刻（[`note_error`] 写入，[`note`] / 退避窗口到期清掉）。
    static FAILED: RefCell<HashMap<String, Instant>> = RefCell::new(HashMap::new());
}

/// 地图缩略图的缓存 key。
///
/// 经纬度按 5 位小数取整：同一地点反复重绘命中同一张，`double` 末位抖动不会打散缓存。
/// 宽高 / scale 参与 key 是因为 TDLib 按 `width × scale` 出图，不同档位是不同的文件。
pub fn tile_key(
    latitude: f64,
    longitude: f64,
    zoom: i32,
    width: i32,
    height: i32,
    scale: i32,
) -> String {
    format!("{latitude:.5}|{longitude:.5}|{zoom}|{width}|{height}|{scale}")
}

/// 已知的缩略图 file id。
pub fn file_for(key: &str) -> Option<i32> {
    TILES.with(|tiles| tiles.borrow().get(key).copied())
}

/// 记录 TDLib 返回的缩略图 file id（App 在 `file` 响应里调用）。
pub fn note(key: &str, file_id: i32) {
    if file_id <= 0 {
        return;
    }
    TILES.with(|tiles| {
        tiles.borrow_mut().insert(key.to_owned(), file_id);
    });
    REQUESTED.with(|requested| {
        requested.borrow_mut().remove(key);
    });
    FAILED.with(|failed| {
        failed.borrow_mut().remove(key);
    });
}

/// 请求失败：清掉「已请求」标记，[`RETRY_AFTER`] 之后允许再试。
///
/// 不清 `TILES`：之前拿到过 file id 时继续用旧图，比空白好。
/// 同时记下失败时刻：绘制侧据此把「转圈」换成「失败底」而不是一直转。
pub fn note_error(key: &str) {
    REQUESTED.with(|requested| {
        requested
            .borrow_mut()
            .insert(key.to_owned(), Instant::now());
    });
    FAILED.with(|failed| {
        failed.borrow_mut().insert(key.to_owned(), Instant::now());
    });
}

/// 这个缩略图是否刚失败过（[`RETRY_AFTER`] 窗口内）。
///
/// 窗口到期会自动清掉记录，退避结束后重新允许请求 / 重新显示加载态。
pub fn failed_for(key: &str) -> bool {
    FAILED.with(|failed| {
        let mut failed = failed.borrow_mut();
        match failed.get(key) {
            Some(at) if at.elapsed() < RETRY_AFTER => true,
            Some(_) => {
                failed.remove(key);
                false
            }
            None => false,
        }
    })
}

/// 切换账号时清空（file id 是按账号的）。
pub fn reset() {
    TILES.with(|tiles| tiles.borrow_mut().clear());
    REQUESTED.with(|requested| requested.borrow_mut().clear());
    FAILED.with(|failed| failed.borrow_mut().clear());
}

/// 一帧登记的请求（由 App 每帧取走）。
pub fn take_requests(ctx: &egui::Context) -> Vec<MapRequest> {
    ctx.data_mut(|data| {
        data.remove_temp::<Vec<MapRequest>>(egui::Id::unique("tdeeeg-map-requests"))
            .unwrap_or_default()
    })
}

fn push_request(ctx: &egui::Context, request: MapRequest) {
    let fresh = REQUESTED.with(|requested| {
        let mut requested = requested.borrow_mut();
        match requested.get(&request.key) {
            Some(at) if at.elapsed() < RETRY_AFTER => false,
            Some(_) => {
                requested.insert(request.key.clone(), Instant::now());
                true
            }
            None => {
                requested.insert(request.key.clone(), Instant::now());
                true
            }
        }
    });
    if !fresh {
        return;
    }
    ctx.data_mut(|data| {
        let mut pending = data
            .get_temp::<Vec<MapRequest>>(egui::Id::unique("tdeeeg-map-requests"))
            .unwrap_or_default();
        pending.push(request);
        data.insert_temp(egui::Id::unique("tdeeeg-map-requests"), pending);
    });
}

// ── 尺寸 ─────────────────────────────────────────────────────────────

/// 地图的显示尺寸：**铺满可用宽度**，高度按源宽高比换算并夹到 [`MAX_H`]。
///
/// 地图块和照片不一样：不按固有宽度收窄、也不居中留白，直接吃满内容列。
/// 照片 / 视频才按固有宽度收窄并居中。
///
/// 所以这里不套 320pt 上限（那样在 460pt 宽的气泡里会空出 140pt 白边）：
/// 宽度永远等于可用宽度，高度 = 宽度 / 宽高比，过长时按 [`MAX_H`] 反算宽度。
///
/// `src_width` / `src_height` 为 0（消息里的位置没有宽高）时用 8:5 的
/// [`DEFAULT_ASPECT`]。
pub fn extent(src_width: i32, src_height: i32, available: f32) -> Vec2 {
    let available = available.max(MIN_W);
    let ratio = if src_width > 0 && src_height > 0 {
        (src_width as f32 / src_height as f32).clamp(0.2, 5.0)
    } else {
        DEFAULT_ASPECT
    };
    // 铺满宽度；高度按比例算，超过 MAX_H 时把这边的宽度收回来（保持比例）。
    let mut width = available;
    let mut height = (width / ratio).max(1.0);
    if height > MAX_H {
        height = MAX_H;
        width = (height * ratio).max(MIN_W);
    }
    vec2(width, height)
}

/// 请求的像素宽高（**缩放前**的基准尺寸）。
///
/// TDLib 的 `width`/`height` 是「应用 scale 之前的像素」（`assets/td_api.tl:17627`），
/// 最终图片是 `width × scale`，所以这里只给**逻辑尺寸**（= 显示尺寸），由 `scale`
/// 把 DPI 倍数补上。
///
/// 关键点是请求尺寸要跟着**实际显示尺寸**走：地图现在铺满内容列，宽度可能是 460
/// 而不是 320，再按 320 请求就会被放大、发糊。这里按显示尺寸等比换算，并保证
/// `width × scale` 不超过 TDLib 的 1024 上限（超了就把基准收小，由贴图放大兜住）。
fn request_pixels(size: Vec2, scale: i32) -> (i32, i32) {
    let mut w = size.x.max(1.0);
    let mut h = size.y.max(1.0);
    // 物理像素上限 1024：先按最长边压缩基准尺寸。
    let max_edge = (PX_MAX as f32) / scale.max(1) as f32;
    if w.max(h) > max_edge {
        let k = max_edge / w.max(h);
        w *= k;
        h *= k;
    }
    let rw = w.round().clamp(PX_MIN as f32, PX_MAX as f32) as i32;
    let rh = h.round().clamp(PX_MIN as f32, PX_MAX as f32) as i32;
    (rw, rh)
}

/// 本帧的缩略图缩放档。
fn pixel_scale(ctx: &egui::Context) -> i32 {
    ctx.pixels_per_point().round().clamp(1.0, 3.0) as i32
}

// ── 绘制 ─────────────────────────────────────────────────────────────

/// 画一块地图并返回交互结果。
///
/// * `width`：本块可用的内容列宽度（地图铺满它，见 [`extent`]）。显式传入而不是读
///   `ui.available_width()`：块是在 `max_rect` 里画的，两者本该相等，但直接读环境
///   宽度会让排版依赖调用方的 Ui 状态，测试里也没法稳定复现。
/// * `src_width` / `src_height`：块的固有宽高，只用来算宽高比（位置消息传 0 走 8:5）。
///   **不限制显示宽度**。
/// * `zoom`：TDLib 地图 zoom（会夹到 13..20）。
/// * `id_salt`：交互 id 的盐，同一消息里多个地图块要各自身份稳定。
pub struct MapSpec<'a, S> {
    pub ui: &'a mut Ui,
    pub width: f32,
    pub latitude: f64,
    pub longitude: f64,
    pub zoom: i32,
    pub src_width: i32,
    pub src_height: i32,
    pub pin: PinKind<'a>,
    pub id_salt: S,
}

/// 消息侧的地图块：[`MapMode::Interactive`]，点击由调用方打开外部地图。
pub fn show<S: std::hash::Hash + std::fmt::Debug>(spec: MapSpec<'_, S>) -> Shown {
    draw(spec, MapMode::Interactive)
}

/// 选址弹窗的静态地图：[`MapMode::Static`]，只画底图 + 中心针。
///
/// 与 [`show`] 共用同一套「请求 / 缓存 / 下载 / 解码」链路，但不把矩形注册成点击
/// 热区（拖动由调用方用同一矩形自己 `interact`），也不画悬停高亮——否则用户拖地图
/// 时整块会闪一下白，而且松手会被当成「点击打开地图」。
///
/// 返回值的 `response` 是 `Sense::hover()` 的空响应，调用方不要拿它判点击。
pub fn show_static<S: std::hash::Hash + std::fmt::Debug>(spec: MapSpec<'_, S>) -> Shown {
    draw(spec, MapMode::Static)
}

fn draw<S: std::hash::Hash + std::fmt::Debug>(spec: MapSpec<'_, S>, mode: MapMode) -> Shown {
    let MapSpec {
        ui,
        width,
        latitude,
        longitude,
        zoom,
        src_width,
        src_height,
        pin,
        id_salt,
    } = spec;
    let size = extent(src_width, src_height, width);
    // 整行占位（与富文本其他媒体块一致：避免左右布局里 available_width 被吃掉）。
    let (slot, slot_response) =
        ui.allocate_exact_size(vec2(width.max(size.x), size.y), Sense::hover());
    let rect = Rect::from_center_size(slot.center(), size);
    // 静态模式不注册点击热区：交互 id 与消息侧分开命名，避免拖动 / 点击互抢指针。
    let interactive = mode == MapMode::Interactive;
    let response = if interactive {
        ui.interact(rect, ui.scope_id().with(("map", id_salt)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
    } else {
        slot_response
    };

    let zoom = zoom.clamp(ZOOM_MIN, ZOOM_MAX);
    let scale = pixel_scale(ui.ctx());
    // 按**实际显示尺寸**请求：铺满宽度后不会被放大发糊。
    let (req_w, req_h) = request_pixels(size, scale);
    let key = tile_key(latitude, longitude, zoom, req_w, req_h, scale);

    let mut painted = false;
    let mut state = LoadState::Idle;
    if let Some(file_id) = file_for(&key) {
        // 真实缩略图走后端媒体缓存（解码 + 圆角烘焙 + 下载调度都在那里）。
        // 传 `AvatarPhoto{file_id}` 而不是 None：文件还没落盘时缓存会按 file_id
        // 排一个 downloadFile，缩略图下载完成后自动替换。
        let photo = AvatarPhoto {
            file_id,
            ..AvatarPhoto::default()
        };
        let preview = media_cache::paint(
            ui,
            rect,
            file_id,
            None,
            Some(&photo),
            CornerRadius::same(RADIUS),
            true,
            crate::tdlib::queue::Priority::Normal,
        );
        painted = preview.painted;
        state = preview.state;
        if !painted && state == LoadState::Pending {
            // 还在解码 / 下载：保持低频刷新，落盘后下一帧就能换真图。
            ui.ctx().request_repaint_after(Duration::from_millis(80));
        }
    }

    let mut failed = false;
    if !painted {
        placeholder(ui, rect);
        // 选址弹窗：底图后面再铺一层网格，下载中 / 失败时不会是一块死灰。
        if !interactive {
            grid(ui, rect);
        }
        // 没有缩略图（还没请求 / 正在下载 / 失败）：登记一次请求。
        // `getMapThumbnailFile` 是本地生成 + 下载，正常几百毫秒内就回。
        push_request(
            ui.ctx(),
            MapRequest {
                key: key.clone(),
                latitude,
                longitude,
                zoom,
                width: req_w,
                height: req_h,
                scale,
                chat_id: current_chat_id(ui),
            },
        );
        // 失败判定必须在 push_request 之后：`note_error` 写的是同一个 key，
        // 退避窗口内它不会重新入队，这一帧就直接画「失败」而不是永远转圈。
        failed = failed_for(&key);
        if !failed && !interactive {
            // 选址弹窗没底图时给一个转圈（消息侧保持 的「只有占位底色」）。
            let spinner = Rect::from_center_size(rect.center(), Vec2::splat(24.0));
            widgets::spinner_at(ui, spinner);
        }
    }

    // 定位针始终画在缩略图之上（针也是覆盖层，不参与底图）。
    paint_pin(ui, rect, pin);
    // 圆角细描边：真实缩略图边缘是方角，靠这圈把圆角和底图分开。
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(RADIUS),
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );

    // 悬停高亮只属于交互块；选址弹窗的指针在自己手里，不要闪白。
    if interactive && (response.hovered() || response.is_pointer_button_down_on()) {
        let alpha = if response.is_pointer_button_down_on() {
            30
        } else {
            14
        };
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(RADIUS),
            Color32::from_white_alpha(alpha),
        );
    }

    Shown {
        rect,
        response,
        state,
        painted,
        failed,
    }
}

/// 缩略图还没到时的占位底色（
/// `ListViewItemPlaceholderBackgroundThemeBrush`：中性灰，不随主题色表走）。
fn placeholder(ui: &Ui, rect: Rect) {
    if rect.width() < 2.0 || rect.height() < 2.0 {
        return;
    }
    ui.painter()
        .rect_filled(rect, CornerRadius::same(RADIUS), placeholder_color());
}

/// 占位底色（中性灰
fn placeholder_color() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgb(0x2f, 0x2f, 0x2f)
    } else {
        Color32::from_rgb(0xe6, 0xe6, 0xe6)
    }
}

/// 选址弹窗的网格底：底图没到 / 下载失败时的可视兜底，也让「正在拖动」有参照物。
///
/// 只在 [`MapMode::Static`] 下画；消息气泡里 就是一块纯占位底色，不铺网格。
fn grid(ui: &Ui, rect: Rect) {
    if rect.width() < 2.0 || rect.height() < 2.0 {
        return;
    }
    let color = theme::blend(theme::divider(), placeholder_color(), 0.35);
    let step = 32.0;
    let stroke = Stroke::new(1.0, color);
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let mut x = rect.left() + step;
    while x < rect.right() {
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], stroke);
        x += step;
    }
    let mut y = rect.top() + step;
    while y < rect.bottom() {
        painter.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], stroke);
        y += step;
    }
}

/// 居中定位针：水滴（主题强调色）+ 白色圆点 / 发送者头像，针尖落在地图中心。
///
/// `VerticalAlignment="Center"`），不参与地图投影，所以不随经纬度移动。
fn paint_pin(ui: &Ui, rect: Rect, pin: PinKind<'_>) {
    let painter = ui.painter();
    let tip = rect.center();
    // 水滴几何：基准 320 宽的地图用 1.0 档，窄地图等比收一点（最窄 0.6 档，
    // 再小针就糊成一团了）。
    let scale = (rect.width() / 320.0).clamp(0.6, 1.0);
    let head_r = 9.0 * scale;
    let stem = 12.0 * scale;
    let head = pos2(tip.x, tip.y - stem);

    // 针尖阴影：让水滴从底图上「浮」起来。
    painter.circle_filled(tip, 3.0 * scale, Color32::from_black_alpha(30));

    let fill = theme::brand();
    // 水滴＝圆头 + 下方三角，三角尖端正好落在中心。
    let half = head_r * 0.82;
    let waist = pos2(tip.x, tip.y - stem * 0.62);
    painter.add(Shape::convex_polygon(
        vec![
            pos2(tip.x - half, waist.y),
            pos2(tip.x + half, waist.y),
            tip,
        ],
        fill,
        Stroke::NONE,
    ));
    painter.circle_filled(head, head_r, fill);

    match pin {
        PinKind::Dot => {
            painter.circle_filled(head, head_r * 0.42, Color32::WHITE);
        }
        PinKind::Avatar(photo) => {
            // 头像嵌在针头里（Size=32 放在 40 宽的针里）。
            let avatar = Rect::from_center_size(head, Vec2::splat(head_r * 1.62));
            crate::ui::components::avatars::paint(
                ui,
                avatar,
                "",
                0,
                Some(photo),
                100,
                false,
                crate::tdlib::queue::Priority::Normal,
            );
            // 头像可能有 minithumbnail / 空标题兜底：再套一圈白环保证针形可读。
            painter.circle_stroke(
                head,
                head_r * 0.86,
                Stroke::new(1.2 * scale, Color32::from_white_alpha(230)),
            );
        }
    }
}

/// 点击地图的打开链接：统一走微软 Bing 地图，`sp=point` 在坐标上落图钉。
///
/// 参数口径 / 标题编码 / 单测都在 [`crate::data::maps`]；这里只负责把坐标带过去。
/// 文档：Microsoft Learn「Create a Custom Map URL」的 collections `point` 类目。
pub fn maps_url(latitude: f64, longitude: f64) -> String {
    crate::data::maps::bing_maps_url(latitude, longitude, "")
}

/// 点击地图打开系统浏览器（微软 Bing 地图）。
pub fn open_in_maps(ctx: &egui::Context, latitude: f64, longitude: f64) {
    ctx.open_url(egui::OpenUrl::new_tab(maps_url(latitude, longitude)));
}

// ── 当前会话 id ──────────────────────────────────────────────────────

const CURRENT_CHAT_ID: &str = "tdeeeg-current-chat-id";

/// 记录本帧绘制消息所属的会话 id（`getMapThumbnailFile` 的 `chat_id` 参数要用）。
///
/// 由 `ui::message::window::RowWindow::show` 在渲染前写入（和头像圆角同一个套路：
/// 内容部件拿不到会话上下文，只能从 egui 临时数据里取）。
pub fn set_current_chat_id(ctx: &egui::Context, chat_id: i64) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique(CURRENT_CHAT_ID), chat_id));
}

/// 当前绘制会话的 id；未知时返回 0（TDLib 允许 0 = 不知道）。
fn current_chat_id(ui: &Ui) -> i64 {
    ui.ctx()
        .data(|data| data.get_temp::<i64>(egui::Id::unique(CURRENT_CHAT_ID)))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extent_fills_available_width_like_official_client() {
        // 地图铺满可用宽度
        // 不再被 320pt 锁住 —— 460 宽的气泡里不留白边。
        let size = extent(800, 533, 460.0);
        assert_eq!(size.x, 460.0, "应铺满 460");
        assert!(
            (size.y - 460.0 * 533.0 / 800.0).abs() < 1.0,
            "高度按比例 {}",
            size.y
        );

        // 200 宽时同样铺满（左侧无白边）。
        let narrow = extent(800, 533, 200.0);
        assert_eq!(narrow.x, 200.0);
        assert!((narrow.x / narrow.y - 800.0 / 533.0).abs() < 0.02);

        // 没有宽高：按 8:5 的兜底比例铺满。
        let plain = extent(0, 0, 460.0);
        assert_eq!(plain.x, 460.0);
        assert!((plain.x / plain.y - DEFAULT_ASPECT).abs() < 0.02);

        // 竖长图不会把视口吃掉：高度夹到 MAX_H，宽度随之收回来。
        let tall = extent(400, 1600, 460.0);
        assert!(tall.y <= MAX_H + 0.5, "高度应夹到 {MAX_H}，实际 {}", tall.y);
        assert!(
            (tall.x / tall.y - 400.0 / 1600.0).abs() < 0.02,
            "夹取后仍保持比例"
        );
    }

    #[test]
    fn request_pixels_follow_display_size_and_clamp_to_1024() {
        // 请求尺寸跟着显示尺寸走（460 宽就按 460 请求），避免放大发糊。
        let (w, h) = request_pixels(vec2(460.0, 306.0), 1);
        assert_eq!(w, 460);
        assert_eq!(h, 306);

        // 3x 时物理像素 = 460×3 = 1380 > 1024：基准被压到 1024/3 ≈ 341。
        let (w, h) = request_pixels(vec2(460.0, 306.0), 3);
        assert_eq!(w, 341);
        assert!(w * 3 <= PX_MAX, "物理像素不能超过 1024：{}", w * 3);
        assert!(
            (w as f32 / h as f32 - 460.0 / 306.0).abs() < 0.02,
            "夹取后保持比例"
        );

        // 极端长条：短边被夹到 16 以上，不会出现 0。
        let (w, h) = request_pixels(vec2(10_000.0, 40.0), 1);
        assert!(w <= PX_MAX && h >= PX_MIN);

        // 极小尺寸也不会算出 0。
        let (w, h) = request_pixels(vec2(1.0, 1.0), 1);
        assert!(w >= PX_MIN && h >= PX_MIN);
    }

    #[test]
    fn tile_key_is_stable_and_distinguishes_zoom_size_and_scale() {
        let a = tile_key(26.346691, -81.45378, 15, 320, 213, 1);
        let b = tile_key(26.3466914, -81.4537801, 15, 320, 213, 1);
        assert_eq!(a, b, "末位抖动应命中同一张缩略图");
        assert_ne!(a, tile_key(26.346691, -81.45378, 16, 320, 213, 1));
        assert_ne!(a, tile_key(26.346691, -81.45378, 15, 640, 426, 1));
        // 同一地点不同 DPI 档是不同的图（TDLib 按 width×scale 出图）。
        assert_ne!(a, tile_key(26.346691, -81.45378, 15, 320, 213, 2));
    }

    #[test]
    fn note_and_error_round_trip() {
        reset();
        assert!(file_for("k").is_none());
        note("k", 42);
        assert_eq!(file_for("k"), Some(42));
        note("k", 0);
        assert_eq!(file_for("k"), Some(42), "0 不是合法 file id，不能覆盖");
        // 失败只清「已请求」标记，不丢已有 file id。
        note_error("k");
        assert_eq!(file_for("k"), Some(42));
        reset();
        assert!(file_for("k").is_none());
    }

    /// 失败标记：`note_error` 之后绘制侧能读到「刚失败」，成功回包（`note`）会清掉它。
    /// 没这个标记，选址弹窗在 TDLib 拒绝时会把转圈永远转下去（V3：要么结果要么错误）。
    #[test]
    fn failed_flag_is_set_by_error_and_cleared_by_success() {
        reset();
        assert!(!failed_for("k"), "没有失败记录时不该报失败");
        note_error("k");
        assert!(failed_for("k"), "note_error 之后应判为失败");
        assert!(!failed_for("other"), "别的 key 不受影响");
        // 退避窗口内的重复失败仍是失败（不会因为一次重试就洗白）。
        note_error("k");
        assert!(failed_for("k"));
        // 成功拿到 file id → 失败标记清掉，下一帧画真图。
        note("k", 7);
        assert!(!failed_for("k"));
        assert_eq!(file_for("k"), Some(7));
        reset();
        assert!(!failed_for("k"), "reset 后应清空失败记录");
    }

    /// 交互 / 静态两种模式的枚举是「同一条绘制链路 + 一个开关」，
    /// 静态模式不能把矩形注册成点击热区（否则拖动会被当成打开地图）。
    #[test]
    fn static_mode_does_not_open_external_maps() {
        let context = egui::Context::default();
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(Rect::from_min_size(
            egui::Pos2::ZERO,
            Vec2::new(400.0, 400.0),
        ));
        let mut output = context.run_ui(raw, |ui| {
            let shown = show_static(MapSpec {
                ui,
                width: 320.0,
                latitude: 39.9042,
                longitude: 116.4074,
                zoom: 16,
                src_width: 0,
                src_height: 0,
                pin: PinKind::Dot,
                id_salt: "static-map",
            });
            // 静态模式的响应不接收点击（Sense::hover）：调用方不能靠它打开地图。
            assert!(!shown.response.clicked());
            assert!(!shown.painted, "首帧没有缩略图");
            assert!(shown.rect.width() > 0.0);
        });
        output.textures_delta.clear();
    }

    #[test]
    fn map_request_is_serializable_for_extra() {
        let request = MapRequest {
            key: "26.1|-81.4|15|320|213|2".to_owned(),
            latitude: 26.1,
            longitude: -81.4,
            zoom: 15,
            width: 320,
            height: 213,
            scale: 2,
            chat_id: 42,
        };
        assert_eq!(request.zoom, request.zoom.clamp(ZOOM_MIN, ZOOM_MAX));
        assert!(!request.key.is_empty());
        // TDLib 的实际出图是 width × scale，最长边不能超过 1024。
        assert!(request.width * request.scale <= PX_MAX);
    }

    #[test]
    fn maps_url_is_microsoft_bing_maps_with_sp_pin() {
        // 点击地图统一打开微软 Bing 地图：`sp=point` 在坐标上落图钉，
        // `cp`/`lvl` 把视野定在同一坐标；不能再回到 Google Maps / OpenStreetMap。
        let url = maps_url(39.9042, 116.4074);
        assert!(
            url.starts_with("https://www.bing.com/maps?sp=point.39.904200_116.407400_"),
            "{url}"
        );
        assert!(url.ends_with("&cp=39.904200~116.407400&lvl=16"), "{url}");
        assert!(
            !url.contains("google.com") && !url.contains("openstreetmap"),
            "{url}"
        );
    }
}
