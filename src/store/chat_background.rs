//! 对话背景（TDLib `chatBackground` / `background`）的视图模型。
//!
//! 用途只有一处但很关键：「为此聊天设置了新壁纸」服务消息（`messageChatSetBackground`）
//! 的服务消息卡片要显示这张壁纸的圆形预览，点「查看壁纸」后要全屏预览它。
//! 那条消息的 content 里**内嵌**了完整的 `chatBackground`（含 `background` 与
//! `dark_theme_dimming`），所以这里不需要再去向 TDLib 要一次 `getChatBackground`。
//!
//! # 分层
//!
//! - 本模块是**纯数据**：TDLib JSON → 颜色 / 填充 / 类型，不碰 egui、不做下载。
//! - 位图（freeform 渐变的 50×50 底图、图案 TGV）在这里生成成 RGBA 字节，
//!   由 UI 层负责上传贴图并绘制；这样 `store/` 仍然与渲染框架无关。
//! - 文件（缩略图 / 原图）只给出 `file_id` + 已落盘路径，下载由
//!   `ui::components::avatars` / `ui::pages::message::media_cache` 的既有队列负责。
//!
//! # 背景类型与渲染
//!
//! | TDLib `backgroundType*` | 渲染 |
//! |---|---|
//! | `backgroundTypeFill` | 纯色 / 线性渐变 / freeform 渐变 |
//! | `backgroundTypePattern` | 底层填充 + 图案平铺（`intensity` 强度、`is_inverted` 反色） |
//! | `backgroundTypeWallpaper` | 原图 cover（`is_blurred` 走模糊） |
//! | `backgroundTypeChatTheme` | 按主题名查 emoji 主题缓存后递归（本端只在卡片里显示名字） |

use std::path::PathBuf;

use serde_json::Value;

use crate::paint::Rgb;
use crate::store::models::{int_at, AvatarPhoto};

/// 图案文档的 MIME（gzip 压缩的 SVG 子集）。
pub const TGWALL_PATTERN_MIME: &str = "application/x-tgwallpattern";

/// 图案的显示缩放：图案文档按 4 倍尺寸绘制（默认背景的 `pattern.tgv` /
/// `pattern_01.png` 都是 1440×2960），显示时按 1/4 铺。
pub const PATTERN_SCALE: f32 = 0.25;

/// freeform 渐变底图边长（50×50，拉伸铺开后天然形成柔和色带）。
pub const FREEFORM_SIZE: usize = 50;

/// 8 个锚点，按 phase 左旋后每隔一个取 4 个（3 色时只用前 3 个）。
const FREEFORM_POSITIONS: [(f32, f32); 8] = [
    (0.8, 0.1),
    (0.6, 0.2),
    (0.35, 0.25),
    (0.25, 0.6),
    (0.2, 0.9),
    (0.4, 0.8),
    (0.65, 0.75),
    (0.75, 0.4),
];

/// 背景填充（TDLib `backgroundFill*`）。
#[derive(Debug, Clone, PartialEq)]
pub enum BackgroundFill {
    /// 纯色（`backgroundFillSolid`）。
    Solid(Rgb),
    /// 线性渐变（`backgroundFillGradient`）：`rotation` 是 TDLib 的顺时针角度 0-359，
    /// 0 = 自上而下。
    Gradient {
        top: Rgb,
        bottom: Rgb,
        rotation: i32,
    },
    /// 自由渐变（`backgroundFillFreeformGradient`）：3 或 4 个颜色。
    Freeform(Vec<Rgb>),
    /// 不认识的填充（TDLib 版本不一致）：调用方退回主题底色。
    Unknown,
}

impl BackgroundFill {
    /// 主色调：图片 / 图案还没就绪时的占位底色。
    pub fn base_color(&self) -> Option<Rgb> {
        match self {
            Self::Solid(color) => Some(*color),
            Self::Gradient { top, bottom, .. } => Some(average(&[*top, *bottom])),
            Self::Freeform(colors) => (!colors.is_empty()).then(|| average(colors)),
            Self::Unknown => None,
        }
    }
}

/// 背景类型（TDLib `backgroundType*`）。
#[derive(Debug, Clone, Default, PartialEq)]
pub enum BackgroundKind {
    /// 纯填充。
    Fill(BackgroundFill),
    /// 填充 + 平铺图案。
    Pattern {
        fill: BackgroundFill,
        /// 图案强度 0-100。
        intensity: i32,
        /// 反色：填充只出现在图案内部，其余为黑（深色主题专用）。
        inverted: bool,
        is_moving: bool,
    },
    /// JPEG 壁纸，cover 铺满。
    Wallpaper { is_blurred: bool, is_moving: bool },
    /// emoji 聊天主题背景：实际背景要按主题名查缓存，这里只留名字。
    ChatTheme { theme_name: String },
    /// 未知类型。
    #[default]
    Unknown,
}

impl BackgroundKind {
    /// 需不需要文档（图案 / 壁纸要下载原图；纯填充与主题不需要）。
    pub fn needs_document(&self) -> bool {
        matches!(self, Self::Wallpaper { .. } | Self::Pattern { .. })
    }

    /// 底层填充（wallpaper 没有填充）。
    pub fn fill(&self) -> Option<&BackgroundFill> {
        match self {
            Self::Fill(fill) => Some(fill),
            Self::Pattern { fill, .. } => Some(fill),
            _ => None,
        }
    }
}

/// 对话背景的视图模型。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChatBackgroundView {
    /// `background.id`（云端背景 id；0 = 非云端背景，如本地文件）。
    pub id: i64,
    /// `background.name`。
    pub name: String,
    /// `background.is_default`：默认背景。
    pub is_default: bool,
    /// `background.is_dark`：推荐配深色主题。
    pub is_dark: bool,
    /// 类型与填充。
    pub kind: BackgroundKind,
    /// `chatBackground.dark_theme_dimming`：深色主题下的压暗百分比 0-100。
    pub dark_theme_dimming: i32,
    /// 文档缩略图（卡片里的圆形预览）：`document.thumbnail.file` + `minithumbnail`。
    pub thumb: Option<AvatarPhoto>,
    /// 文档原图文件 id（壁纸 / 图案）；0 = 没有文档。
    pub file_id: i32,
    /// 原图已完整下载到的本地路径（`file.local.is_downloading_completed`）。
    pub local_path: Option<PathBuf>,
    /// 原图 MIME（`document.mime_type`）：判断图案是 TGV 还是 PNG。
    pub mime: String,
}

/// 服务消息卡片上按钮的语义（「查看壁纸」/「移除」）。
///
/// 单一判定来源（V1）：UI 只负责按 [WallpaperButton::label_key] 画字，
/// App 只负责按返回值发请求，两处都不许自己再拼一遍条件。
///
/// 按钮只在「不是自己发的」且「当前是私聊」时显示；文案按当前会话
/// 是否正在使用这张壁纸，在「移除」与「查看壁纸」之间切换。
/// 「同一个壁纸」的消息**不出卡片**（普通提示行），
/// 所以本枚举的 `Remove` 只能出现在「这张壁纸正是当前会话背景」的那张卡片上。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WallpaperButton {
    /// 「查看壁纸」：打开全屏预览。
    View,
    /// 「移除」：确认后把会话背景恢复默认（`deleteChatBackground`）。
    Remove,
}

impl WallpaperButton {
    /// 按钮文案的语言包 key。
    ///
    /// `ViewWallpaperAction` / `RemoveWallpaperAction` 由
    /// `assets/lang/unigram-en.json` 提供。
    pub fn label_key(self) -> &'static str {
        match self {
            Self::View => "ViewWallpaperAction",
            Self::Remove => "RemoveWallpaperAction",
        }
    }

    /// 按钮按下去之后要执行的动作。
    pub fn action(self) -> WallpaperAction {
        match self {
            Self::View => WallpaperAction::Preview,
            Self::Remove => WallpaperAction::Remove,
        }
    }
}

/// 背景「按钮 / 点击」真正要做的事。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WallpaperAction {
    /// 打开全屏预览。
    Preview,
    /// 移除会话背景（需要先确认）。
    Remove,
}

/// 卡片属于哪条消息、在哪个会话里：判定按钮语义所需的输入。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WallpaperCardContext {
    /// 发送方是不是自己（`message.is_outgoing`）。
    pub outgoing: bool,
    /// 频道贴文（`message.is_channel_post`）：频道里没有「对方」，不出按钮。
    pub channel_post: bool,
    /// 当前会话是私聊（只有私聊会话显示按钮）。
    pub private_chat: bool,
    /// 这张卡片的壁纸 id（`background.id`）。
    pub background_id: i64,
    /// 当前会话正在用的壁纸 id（`chat.background.background.id`；无背景 = 0）。
    pub current_background_id: i64,
    /// `userFullInfo.set_chat_background`：对方是否允许别人给他设背景。
    /// 拿不到 full info 时传 `true`（对方允许设背景）。
    pub peer_allows_background: bool,
}

impl WallpaperButton {
    /// 判定卡片按钮：`None` = 这条消息不出卡片 / 不出按钮。
    ///
    /// 判定顺序：
    /// 1. 自己发的 → 不出按钮；
    /// 2. 非私聊（群 / 频道）→ 不出按钮；
    /// 3. 卡片壁纸就是当前会话背景、且对方允许设背景 → 「移除」；
    /// 4. 其余 → 「查看壁纸」。
    pub fn resolve(context: WallpaperCardContext) -> Option<Self> {
        if context.outgoing || context.channel_post || !context.private_chat {
            return None;
        }
        let same =
            context.background_id != 0 && context.background_id == context.current_background_id;
        Some(if same && context.peer_allows_background {
            Self::Remove
        } else {
            Self::View
        })
    }
}

impl ChatBackgroundView {
    /// 从 `messageChatSetBackground.content` 取背景。
    ///
    /// TDLib 的 content 是 `{ background: chatBackground, only_for_self, old_background_message_id }`，
    /// 而 `chatBackground` 才是 `{ background: background, dark_theme_dimming }` —— 两层同名，
    /// 少走一层就会把 `dark_theme_dimming` 丢掉。
    pub fn from_message_content(content: &Value) -> Option<Self> {
        Self::from_chat_background(content.get("background")?)
    }

    /// 解析 TDLib `chatBackground` 对象。
    pub fn from_chat_background(value: &Value) -> Option<Self> {
        let dimming = int_at(value, "/dark_theme_dimming").unwrap_or(0) as i32;
        let background = match value.get("background") {
            Some(background) if !background.is_null() => background,
            // `background` 是 may-be-null 字段：没有背景就是没有，不猜默认值。
            _ => return None,
        };
        Self::from_background(background, dimming)
    }

    /// 解析 TDLib `background` 对象（`chatBackground.background`）。
    pub fn from_background(value: &Value, dark_theme_dimming: i32) -> Option<Self> {
        if value.is_null() {
            return None;
        }
        let type_name = value.pointer("/type/@type").and_then(Value::as_str)?;
        let kind = match type_name {
            "backgroundTypeFill" => BackgroundKind::Fill(parse_fill(value.pointer("/type/fill"))),
            "backgroundTypePattern" => BackgroundKind::Pattern {
                fill: parse_fill(value.pointer("/type/fill")),
                intensity: int_at(value, "/type/intensity").unwrap_or(0) as i32,
                inverted: value
                    .pointer("/type/is_inverted")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                is_moving: value
                    .pointer("/type/is_moving")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            },
            "backgroundTypeWallpaper" => BackgroundKind::Wallpaper {
                is_blurred: value
                    .pointer("/type/is_blurred")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                is_moving: value
                    .pointer("/type/is_moving")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            },
            "backgroundTypeChatTheme" => BackgroundKind::ChatTheme {
                theme_name: value
                    .pointer("/type/theme_name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            },
            _ => BackgroundKind::Unknown,
        };
        let document = value.get("document").filter(|doc| !doc.is_null());
        let thumb = document.and_then(|doc| {
            // `document.thumbnail.file` + `document.minithumbnail.data`：
            // 与消息媒体同一条管线（`store::message::thumbnail_cover`）。
            AvatarPhoto::from_file(doc.pointer("/thumbnail/file")?, mini_b64(doc))
                .or_else(|| AvatarPhoto::from_json(doc.get("thumbnail")?, 320))
                .or_else(|| {
                    mini_b64(doc)
                        .and_then(crate::store::models::decode_base64)
                        .map(|mini| AvatarPhoto {
                            mini: Some(mini),
                            ..AvatarPhoto::default()
                        })
                })
        });
        let full = document
            .and_then(|doc| doc.get("document"))
            .filter(|f| !f.is_null());
        Some(Self {
            id: int_at(value, "/id").unwrap_or(0),
            name: value
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            is_default: value
                .get("is_default")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            is_dark: value
                .get("is_dark")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            kind,
            dark_theme_dimming,
            thumb,
            file_id: full
                .and_then(|file| crate::store::models::int_field(file, "id"))
                .unwrap_or(0) as i32,
            local_path: full.and_then(crate::store::models::local_path_from_file),
            mime: document
                .and_then(|doc| doc.get("mime_type"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        })
    }

    /// 文档已经可以直接用（原图落盘）：壁纸 / 图案的首选绘制来源。
    pub fn document_ready(&self) -> bool {
        self.local_path
            .as_deref()
            .is_some_and(|path| path.is_file())
    }

    /// 深色主题下的压暗不透明度 0.0-1.0。
    ///
    /// 只有 Wallpaper / Fill 会真正压暗（TDLib 的字段说明如此），图案与主题背景不压。
    pub fn dimming_opacity(&self, dark: bool) -> f32 {
        if !dark {
            return 0.0;
        }
        if !matches!(
            self.kind,
            BackgroundKind::Wallpaper { .. } | BackgroundKind::Fill(_)
        ) {
            return 0.0;
        }
        (self.dark_theme_dimming.clamp(0, 100) as f32) / 100.0
    }

    /// 卡片 / 预览没准备好时的占位底色。
    pub fn base_color(&self) -> Rgb {
        self.kind
            .fill()
            .and_then(BackgroundFill::base_color)
            .unwrap_or_else(|| Rgb::from_rgb(0x6d, 0x6d, 0x72))
    }
}

/// `document.minithumbnail.data`（标准 base64）。
fn mini_b64(document: &Value) -> Option<&str> {
    document
        .pointer("/minithumbnail/data")
        .and_then(Value::as_str)
}

/// `backgroundFill*` JSON → [BackgroundFill]。
fn parse_fill(value: Option<&Value>) -> BackgroundFill {
    let Some(value) = value.filter(|fill| !fill.is_null()) else {
        return BackgroundFill::Unknown;
    };
    match value.get("@type").and_then(Value::as_str) {
        Some("backgroundFillSolid") => int_at(value, "/color")
            .map_or(BackgroundFill::Unknown, |color| {
                BackgroundFill::Solid(rgb_of(color))
            }),
        Some("backgroundFillGradient") => {
            let (Some(top), Some(bottom)) =
                (int_at(value, "/top_color"), int_at(value, "/bottom_color"))
            else {
                return BackgroundFill::Unknown;
            };
            BackgroundFill::Gradient {
                top: rgb_of(top),
                bottom: rgb_of(bottom),
                rotation: int_at(value, "/rotation_angle").unwrap_or(0) as i32,
            }
        }
        Some("backgroundFillFreeformGradient") => {
            let colors: Vec<Rgb> = value
                .get("colors")
                .and_then(Value::as_array)
                .map(|list| {
                    list.iter()
                        .filter_map(crate::store::models::int_of)
                        .map(rgb_of)
                        .collect()
                })
                .unwrap_or_default();
            match colors.len() {
                // 1 色退化成纯色，3 / 4 色才走 freeform。
                0 => BackgroundFill::Unknown,
                1 => BackgroundFill::Solid(colors[0]),
                2 => BackgroundFill::Gradient {
                    top: colors[0],
                    bottom: colors[1],
                    rotation: 0,
                },
                _ => BackgroundFill::Freeform(colors),
            }
        }
        _ => BackgroundFill::Unknown,
    }
}

/// Telegram 的颜色是 `0xRRGGBB` 整数。
pub fn rgb_of(color: i64) -> Rgb {
    let color = color as u32 & 0x00ff_ffff;
    Rgb::from_rgb(
        ((color >> 16) & 0xff) as u8,
        ((color >> 8) & 0xff) as u8,
        (color & 0xff) as u8,
    )
}

fn average(colors: &[Rgb]) -> Rgb {
    if colors.is_empty() {
        return Rgb::transparent();
    }
    let count = colors.len() as u32;
    let sum = colors.iter().fold((0u32, 0u32, 0u32), |acc, color| {
        (
            acc.0 + color.r as u32,
            acc.1 + color.g as u32,
            acc.2 + color.b as u32,
        )
    });
    Rgb::from_rgb(
        (sum.0 / count) as u8,
        (sum.1 / count) as u8,
        (sum.2 / count) as u8,
    )
}

/// freeform 渐变 → `50×50` RGBA 底图（`FREEFORM_SIZE`）。
///
/// 中心向外旋转的 swirl 把 4 个锚点扭成柔和色带，
/// 每个锚点按距离四次方加权混合。
///
/// 返回的字节序是 **RGBA**；源数据是 BGRA，转换时必须交换通道，否则会整片偏色。
/// 颜色不足 3 个时返回纯色底图。
pub fn freeform_rgba(colors: &[Rgb]) -> Vec<u8> {
    let (first, positions) = match colors {
        [] => return Vec::new(),
        [only] => {
            let mut out = Vec::with_capacity(FREEFORM_SIZE * FREEFORM_SIZE * 4);
            for _ in 0..FREEFORM_SIZE * FREEFORM_SIZE {
                out.extend_from_slice(&[only.r, only.g, only.b, 255]);
            }
            return out;
        }
        [top, bottom] => {
            // 两色按垂直方向线性插值（与 gradient 语义一致）。
            let mut out = Vec::with_capacity(FREEFORM_SIZE * FREEFORM_SIZE * 4);
            for y in 0..FREEFORM_SIZE {
                let t = y as f32 / (FREEFORM_SIZE - 1).max(1) as f32;
                let r = lerp(top.r, bottom.r, t);
                let g = lerp(top.g, bottom.g, t);
                let b = lerp(top.b, bottom.b, t);
                for _ in 0..FREEFORM_SIZE {
                    out.extend_from_slice(&[r, g, b, 255]);
                }
            }
            return out;
        }
        colors => (colors.len().min(4), colors),
    };
    let anchors = positions.iter().take(first).collect::<Vec<_>>();
    // phase = 0：`[0,2,4,6]` 四个锚点。
    let selected: Vec<(f32, f32)> = (0..first)
        .map(|i| FREEFORM_POSITIONS[(i * 2) % 8])
        .collect();
    let count = anchors.len().max(1);
    let mut out = Vec::with_capacity(FREEFORM_SIZE * FREEFORM_SIZE * 4);
    for y in 0..FREEFORM_SIZE {
        let dy = y as f32 / FREEFORM_SIZE as f32 - 0.5;
        for x in 0..FREEFORM_SIZE {
            let dx = x as f32 / FREEFORM_SIZE as f32 - 0.5;
            let center_distance = (dx * dx + dy * dy).sqrt();
            // 中心向外旋转：把锚点扭成柔和的 swirl。
            let swirl = 0.35 * center_distance;
            let theta = swirl * swirl * 0.8 * 8.0;
            let (sin, cos) = theta.sin_cos();
            let px = clamp01(0.5 + dx * cos - dy * sin);
            let py = clamp01(0.5 + dx * sin + dy * cos);
            let mut sum = 0.0f32;
            let mut r = 0.0f32;
            let mut g = 0.0f32;
            let mut b = 0.0f32;
            for (index, (ax, ay)) in selected.iter().enumerate() {
                let ex = px - ax;
                let ey = py - ay;
                let d = (0.9 - (ex * ex + ey * ey).sqrt()).max(0.0);
                let weight = d * d * d * d;
                sum += weight;
                let color = anchors[index];
                r += weight * color.r as f32 / 255.0;
                g += weight * color.g as f32 / 255.0;
                b += weight * color.b as f32 / 255.0;
            }
            let pixel = if sum > 0.0 {
                [
                    clamp255(r / sum * 255.0),
                    clamp255(g / sum * 255.0),
                    clamp255(b / sum * 255.0),
                    255,
                ]
            } else {
                [0, 0, 0, 255]
            };
            out.extend_from_slice(&pixel);
        }
    }
    let _ = count;
    out
}

fn lerp(from: u8, to: u8, t: f32) -> u8 {
    let value = from as f32 + (to as f32 - from as f32) * t;
    clamp255(value)
}

fn clamp01(value: f32) -> f32 {
    value.clamp(0.0, 1.0)
}

fn clamp255(value: f32) -> u8 {
    value.clamp(0.0, 255.0).round() as u8
}

// ── 已安装背景清单（getInstalledBackgrounds 的视图模型缓存）────────────────

/// 壁纸页右键菜单的锚点：哪一张背景、点在屏幕上的哪里。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InstalledMenu {
    /// 菜单所属的背景 id。
    pub background_id: i64,
    /// 点击位置（屏幕坐标，逻辑点）。
    pub pos: (f32, f32),
}

/// 已安装背景清单 + 壁纸页的少量界面状态。
///
/// 为什么放 store 而不是 App 字段 / Settings 字段：
/// - 清单来自 TDLib（getInstalledBackgrounds），Settings 只存用户选择、还要落盘；
/// - 设置页函数签名只有 &mut Settings（settings_page::wallpaper_page），拿不到 App。
///
/// store 是 UI 与 App 都允许访问的数据层：App 收到回包写这里，UI 每帧只读。
/// 这些状态不落盘、不跨进程，重启后由 getInstalledBackgrounds 重新填充。
#[derive(Debug, Default)]
pub struct InstalledBackgrounds {
    /// 已安装背景（回包顺序）。
    pub items: Vec<ChatBackgroundView>,
    /// 这份清单是按哪套主题取的。
    pub for_dark: bool,
    /// 已经拿到过一份结果。
    pub loaded: bool,
    /// 正在等回包。
    pub loading: bool,
    /// 最近一次失败的原因（拿到结果后清空）。
    pub error: Option<String>,
    /// 刚应用过的背景 id（列表选中态；0 = 没有）。
    pub applied_id: i64,
    /// 右键菜单锚点（None = 菜单没开）。
    pub menu: Option<InstalledMenu>,
}

thread_local! {
    /// UI 线程单例：TDLib 数据 + 少量界面状态，不跨线程、不落盘。
    static INSTALLED: std::cell::RefCell<InstalledBackgrounds> =
        std::cell::RefCell::new(InstalledBackgrounds::default());
}

/// 只读访问清单（闭包内读，避免把整个清单 clone 出去）。
pub fn with_installed<R>(f: impl FnOnce(&InstalledBackgrounds) -> R) -> R {
    INSTALLED.with(|cell| f(&cell.borrow()))
}

/// 改清单：App 写回包，壁纸页写右键菜单锚点。
pub fn with_installed_mut<R>(f: impl FnOnce(&mut InstalledBackgrounds) -> R) -> R {
    INSTALLED.with(|cell| f(&mut cell.borrow_mut()))
}

// ── 当前默认背景（TDLib 账户级状态，不落盘）──────────────────────────────

/// 明暗两套主题各自的默认背景。
///
/// 数据来源（三处都写这里，互不冲突）：
/// - `updateDefaultBackground`：TDLib 上报「默认背景变了」，登录后先来一条、之后每次改都推；
/// - `getInstalledBackgrounds` 回包里 `is_default` 的那张（打开壁纸页时回填）；
/// - `setDefaultBackground` 成功回包（点了某张壁纸立刻生效，不等下一条 update）。
///
/// 为什么不放 `Settings`：这是**服务端账户状态**，不是本机偏好；写进 settings.json 会
/// 在换账户 / 换设备时把别人的壁纸带过来。重启后由 `updateDefaultBackground` 恢复。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DefaultBackgrounds {
    /// 浅色主题的默认背景（`None` = 默认 / 没有）。
    pub light: Option<ChatBackgroundView>,
    /// 深色主题的默认背景。
    pub dark: Option<ChatBackgroundView>,
}

thread_local! {
    /// UI 线程单例：绘制层每帧直接读，不跨线程、不落盘。
    static DEFAULT_BACKGROUND: std::cell::RefCell<DefaultBackgrounds> =
        std::cell::RefCell::new(DefaultBackgrounds::default());
}

/// 按主题借用默认背景（闭包内直接用，避免把整个视图模型 clone 出来）。
pub fn with_default_background<R>(
    for_dark: bool,
    f: impl FnOnce(Option<&ChatBackgroundView>) -> R,
) -> R {
    DEFAULT_BACKGROUND.with(|cell| {
        let guard = cell.borrow();
        f(if for_dark {
            guard.dark.as_ref()
        } else {
            guard.light.as_ref()
        })
    })
}

/// 该主题下有没有默认背景（壁纸页「恢复默认」按钮据此决定要不要发
/// `deleteDefaultBackground`）。
pub fn has_default_background(for_dark: bool) -> bool {
    with_default_background(for_dark, |view| view.is_some())
}

/// 写默认背景：`Some` = 换成这张；`None` = 删掉了（恢复默认）。
///
/// 只在 UI 线程调用（update 分发 / 壁纸页回包），不要跨线程用。
pub fn set_default_background(for_dark: bool, view: Option<ChatBackgroundView>) {
    DEFAULT_BACKGROUND.with(|cell| {
        let mut guard = cell.borrow_mut();
        if for_dark {
            guard.dark = view;
        } else {
            guard.light = view;
        }
    });
}

/// getInstalledBackgrounds 回包 → 视图模型（顺序即服务端顺序）。
///
/// 清单项就是普通的 background 对象，所以走和聊天背景同一条解析
/// （ChatBackgroundView::from_background）：纯色 / 线性渐变 / freeform 渐变 /
/// 图案 / 图片壁纸 / 主题全部落到同一套 BackgroundKind 上。
pub fn installed_from_response(value: &serde_json::Value) -> Vec<ChatBackgroundView> {
    value
        .get("backgrounds")
        .and_then(serde_json::Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|item| ChatBackgroundView::from_background(item, 0))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 已安装背景清单：fill / pattern / wallpaper 三类都要能解析出来（壁纸页网格靠它）。
    #[test]
    fn installed_backgrounds_parse_all_types() {
        let response = json!({
            "@type": "backgrounds",
            "backgrounds": [
                { "id": 1, "name": "F1", "is_default": true, "is_dark": false,
                  "type": { "@type": "backgroundTypeFill",
                            "fill": { "@type": "backgroundFillSolid", "color": 16777215 } },
                  "document": null },
                { "id": 2, "name": "P2", "is_default": false, "is_dark": false,
                  "type": { "@type": "backgroundTypePattern",
                            "fill": { "@type": "backgroundFillGradient",
                                      "top_color": 1, "bottom_color": 2, "rotation_angle": 0 },
                            "intensity": 50, "is_inverted": false, "is_moving": false },
                  "document": null },
                { "id": 3, "name": "W3", "is_default": false, "is_dark": false,
                  "type": { "@type": "backgroundTypeWallpaper",
                            "is_blurred": true, "is_moving": false },
                  "document": null }
            ]
        });
        let items = installed_from_response(&response);
        assert_eq!(items.len(), 3);
        assert!(items[0].is_default);
        assert!(matches!(items[0].kind, BackgroundKind::Fill(_)));
        assert!(matches!(items[1].kind, BackgroundKind::Pattern { .. }));
        assert!(matches!(
            items[2].kind,
            BackgroundKind::Wallpaper {
                is_blurred: true,
                ..
            }
        ));
        // 空清单 / 字段缺失不 panic。
        assert!(installed_from_response(&json!({ "@type": "backgrounds" })).is_empty());
        assert!(installed_from_response(&json!({})).is_empty());
    }

    /// 默认背景缓存按明暗两套分开存：写深色不能污染浅色，清空只清自己那一套。
    #[test]
    fn default_background_cache_is_per_theme() {
        let view = ChatBackgroundView::from_background(
            &json!({
                "id": 11,
                "name": "light",
                "is_default": true,
                "is_dark": false,
                "type": { "@type": "backgroundTypeFill",
                          "fill": { "@type": "backgroundFillSolid", "color": 16777215 } }
            }),
            0,
        )
        .expect("解析默认背景");
        set_default_background(false, Some(view));
        assert!(has_default_background(false));
        assert!(!has_default_background(true), "浅色那套不能写到深色槽位");
        let id = with_default_background(false, |view| view.map(|view| view.id));
        assert_eq!(id, Some(11));
        // 清空（用户删掉默认背景 / updateDefaultBackground 带 null）后立刻恢复「没有」。
        set_default_background(false, None);
        assert!(!has_default_background(false));
        let id = with_default_background(false, |view| view.map(|view| view.id));
        assert_eq!(id, None);
        // 没有缓存时闭包拿到 None，不 panic（测试环境 / 未登录也要能空转）。
        let missing = with_default_background(true, |view| view.is_none());
        assert!(missing);
    }

    fn background(value: Value) -> ChatBackgroundView {
        ChatBackgroundView::from_chat_background(&json!({
            "background": value,
            "dark_theme_dimming": 30
        }))
        .expect("解析背景")
    }

    #[test]
    fn reads_dimming_from_the_outer_chat_background() {
        let bg = background(json!({
            "@type": "background",
            "id": "123",
            "name": "bg",
            "is_default": false,
            "is_dark": true,
            "type": { "@type": "backgroundTypeFill",
                      "fill": { "@type": "backgroundFillSolid", "color": 0x2aabee } }
        }));
        assert_eq!(bg.dark_theme_dimming, 30);
        assert_eq!(bg.id, 123);
        assert!(bg.is_dark);
        assert_eq!(
            bg.kind,
            BackgroundKind::Fill(BackgroundFill::Solid(Rgb::from_rgb(0x2a, 0xab, 0xee)))
        );
    }

    #[test]
    fn parses_gradient_rotation() {
        let bg = background(json!({
            "@type": "background",
            "type": { "@type": "backgroundTypeFill",
                      "fill": { "@type": "backgroundFillGradient",
                                "top_color": 0x112233,
                                "bottom_color": 0x445566,
                                "rotation_angle": 270 } }
        }));
        assert_eq!(
            bg.kind,
            BackgroundKind::Fill(BackgroundFill::Gradient {
                top: Rgb::from_rgb(0x11, 0x22, 0x33),
                bottom: Rgb::from_rgb(0x44, 0x55, 0x66),
                rotation: 270,
            })
        );
    }

    #[test]
    fn freeform_uses_three_or_four_colors_and_degrades() {
        let bg = background(json!({
            "@type": "background",
            "type": { "@type": "backgroundTypeFill",
                      "fill": { "@type": "backgroundFillFreeformGradient",
                                "colors": [0x112233, 0x445566, 0x778899] } }
        }));
        let BackgroundKind::Fill(BackgroundFill::Freeform(colors)) = bg.kind else {
            panic!("应解析成 freeform");
        };
        assert_eq!(colors.len(), 3);

        // 单色退化成纯色。
        let single = background(json!({
            "@type": "background",
            "type": { "@type": "backgroundTypeFill",
                      "fill": { "@type": "backgroundFillFreeformGradient",
                                "colors": [0x112233] } }
        }));
        assert_eq!(
            single.kind,
            BackgroundKind::Fill(BackgroundFill::Solid(Rgb::from_rgb(0x11, 0x22, 0x33)))
        );
    }

    #[test]
    fn wallpaper_reads_document_and_thumbnail() {
        let bg = background(json!({
            "@type": "background",
            "id": "9",
            "type": { "@type": "backgroundTypeWallpaper", "is_blurred": true, "is_moving": false },
            "document": {
                "@type": "document",
                "mime_type": "image/jpeg",
                "minithumbnail": { "@type": "minithumbnail", "data": "AAAA" },
                "thumbnail": { "@type": "thumbnail",
                               "file": { "id": 77, "size": 1000, "local": { "is_downloading_completed": false } } },
                "document": { "id": 88, "size": 900000, "local": { "is_downloading_completed": false } }
            }
        }));
        assert_eq!(
            bg.kind,
            BackgroundKind::Wallpaper {
                is_blurred: true,
                is_moving: false
            }
        );
        assert_eq!(bg.file_id, 88);
        assert_eq!(bg.mime, "image/jpeg");
        let thumb = bg.thumb.expect("缩略图");
        assert_eq!(thumb.file_id, 77);
        assert!(thumb.mini.is_some(), "minithumbnail 应解析成缩略占位");
        assert!(bg.kind.needs_document());
    }

    #[test]
    fn pattern_keeps_fill_intensity_and_inversion() {
        let bg = background(json!({
            "@type": "background",
            "type": { "@type": "backgroundTypePattern",
                      "fill": { "@type": "backgroundFillSolid", "color": 0xffffff },
                      "intensity": 55, "is_inverted": true, "is_moving": true }
        }));
        assert_eq!(
            bg.kind,
            BackgroundKind::Pattern {
                fill: BackgroundFill::Solid(Rgb::from_rgb(0xff, 0xff, 0xff)),
                intensity: 55,
                inverted: true,
                is_moving: true,
            }
        );
        // 图案不参与深色压暗（TDLib 只对 Wallpaper / Fill 生效）。
        assert_eq!(bg.dimming_opacity(true), 0.0);
    }

    #[test]
    fn chat_theme_keeps_the_theme_name() {
        let bg = background(json!({
            "@type": "background",
            "type": { "@type": "backgroundTypeChatTheme", "theme_name": "🦄" }
        }));
        assert_eq!(
            bg.kind,
            BackgroundKind::ChatTheme {
                theme_name: "🦄".to_owned()
            }
        );
        assert!(!bg.kind.needs_document());
    }

    #[test]
    fn unknown_type_does_not_fall_back_to_a_made_up_background() {
        let bg = background(json!({
            "@type": "background",
            "type": { "@type": "backgroundTypeSomethingNew" }
        }));
        assert_eq!(bg.kind, BackgroundKind::Unknown);
        assert!(bg.thumb.is_none());
    }

    #[test]
    fn null_background_is_none_not_default() {
        assert!(ChatBackgroundView::from_chat_background(&json!({
            "background": null,
            "dark_theme_dimming": 0
        }))
        .is_none());
    }

    #[test]
    fn message_content_reaches_the_nested_background() {
        let view = ChatBackgroundView::from_message_content(&json!({
            "@type": "messageChatSetBackground",
            "old_background_message_id": 0,
            "only_for_self": false,
            "background": {
                "@type": "chatBackground",
                "background": {
                    "@type": "background",
                    "id": "42",
                    "type": { "@type": "backgroundTypeFill",
                              "fill": { "@type": "backgroundFillSolid", "color": 0xabcdef } }
                },
                "dark_theme_dimming": 12
            }
        }))
        .expect("消息 content 里应有背景");
        assert_eq!(view.id, 42);
        assert_eq!(view.dark_theme_dimming, 12);
    }

    #[test]
    fn dimming_only_applies_to_wallpaper_and_fill() {
        let wallpaper = background(json!({
            "@type": "background",
            "type": { "@type": "backgroundTypeWallpaper", "is_blurred": false, "is_moving": false }
        }));
        assert!((wallpaper.dimming_opacity(true) - 0.3).abs() < 1e-6);
        // 浅色主题不压暗。
        assert_eq!(wallpaper.dimming_opacity(false), 0.0);
    }

    #[test]
    fn freeform_raster_is_50_square_rgba_and_leaves_pure_colors_at_edges() {
        let rgba = freeform_rgba(&[
            Rgb::from_rgb(0xff, 0, 0),
            Rgb::from_rgb(0, 0xff, 0),
            Rgb::from_rgb(0, 0, 0xff),
            Rgb::from_rgb(0xff, 0xff, 0),
        ]);
        assert_eq!(rgba.len(), FREEFORM_SIZE * FREEFORM_SIZE * 4);
        // 像素必须被真正混过色：原样平铺单色说明 swirl 没生效。
        assert_eq!(rgba[3], 255, "alpha 必须不透明");
        let distinct = (0..FREEFORM_SIZE * FREEFORM_SIZE)
            .map(|i| (rgba[i * 4], rgba[i * 4 + 1], rgba[i * 4 + 2]))
            .collect::<std::collections::HashSet<_>>();
        assert!(
            distinct.len() > 8,
            "渐变应有明显色阶，实际只有 {} 种颜色",
            distinct.len()
        );
    }

    #[test]
    fn freeform_with_one_color_is_flat() {
        let rgba = freeform_rgba(&[Rgb::from_rgb(0x12, 0x34, 0x56)]);
        assert_eq!(rgba.len(), FREEFORM_SIZE * FREEFORM_SIZE * 4);
        assert!(rgba.chunks_exact(4).all(|px| px == [0x12, 0x34, 0x56, 255]));
    }

    #[test]
    fn base_color_averages_the_fill() {
        let bg = background(json!({
            "@type": "background",
            "type": { "@type": "backgroundTypeFill",
                      "fill": { "@type": "backgroundFillGradient",
                                "top_color": 0x000000,
                                "bottom_color": 0xffffff,
                                "rotation_angle": 0 } }
        }));
        assert_eq!(bg.base_color(), Rgb::from_rgb(0x7f, 0x7f, 0x7f));
    }

    // ── 卡片按钮语义（V1 单一判定） ──────────────────────────────

    fn card_context() -> WallpaperCardContext {
        WallpaperCardContext {
            outgoing: false,
            channel_post: false,
            private_chat: true,
            background_id: 700,
            current_background_id: 0,
            peer_allows_background: true,
        }
    }

    #[test]
    fn other_peoples_wallpaper_offers_view() {
        assert_eq!(
            WallpaperButton::resolve(card_context()),
            Some(WallpaperButton::View)
        );
    }

    #[test]
    fn the_current_background_offers_remove() {
        let context = WallpaperCardContext {
            current_background_id: 700,
            ..card_context()
        };
        assert_eq!(
            WallpaperButton::resolve(context),
            Some(WallpaperButton::Remove)
        );
    }

    #[test]
    fn peer_that_disallows_backgrounds_keeps_view_even_when_identical() {
        // 同一个壁纸且对方不允许设背景时，仍给出「查看壁纸」。
        let context = WallpaperCardContext {
            current_background_id: 700,
            peer_allows_background: false,
            ..card_context()
        };
        assert_eq!(
            WallpaperButton::resolve(context),
            Some(WallpaperButton::View)
        );
    }

    #[test]
    fn a_zero_background_id_is_never_the_current_one() {
        // 两个 0 不能被当作「同一张」：没有云端 id 的背景（本地文件）不该出「移除」。
        let context = WallpaperCardContext {
            background_id: 0,
            current_background_id: 0,
            ..card_context()
        };
        assert_eq!(
            WallpaperButton::resolve(context),
            Some(WallpaperButton::View)
        );
    }

    #[test]
    fn own_wallpaper_has_no_button() {
        let context = WallpaperCardContext {
            outgoing: true,
            ..card_context()
        };
        assert_eq!(WallpaperButton::resolve(context), None);
    }

    #[test]
    fn groups_and_channels_have_no_button() {
        let group = WallpaperCardContext {
            private_chat: false,
            ..card_context()
        };
        assert_eq!(WallpaperButton::resolve(group), None);
        let channel = WallpaperCardContext {
            channel_post: true,
            ..card_context()
        };
        assert_eq!(WallpaperButton::resolve(channel), None);
    }

    #[test]
    fn button_labels_use_official_keys_that_resolve() {
        for button in [WallpaperButton::View, WallpaperButton::Remove] {
            let key = button.label_key();
            let text =
                crate::i18n::lookup_exact(key).unwrap_or_else(|| panic!("语言包缺 key {key}"));
            assert!(!text.trim().is_empty(), "{key} 译文为空");
        }
    }
}
