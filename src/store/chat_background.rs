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
        self.local_path.as_deref().is_some_and(|path| {
            path.is_file() || path == std::path::Path::new(BUNDLED_PATTERN_PATH)
        })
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
    /// 菜单所属的明暗清单。
    pub for_dark: bool,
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
pub struct InstalledSet {
    pub items: Vec<ChatBackgroundView>,
    pub loaded: bool,
    pub loading: bool,
    pub error: Option<String>,
    pub applied_id: i64,
}

/// 明暗各一份已安装清单：切换主题或切换「正在编辑」的主题时，
/// 不能把另一套的列表当成当前列表。
#[derive(Debug, Default)]
pub struct InstalledBackgrounds {
    /// 当前展示的清单（for_dark 对应下面哪一份）。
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
    /// 两套主题的清单缓存。
    pub sets: [InstalledSet; 2],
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

/// 把当前展示的清单切成指定主题的一套（已缓存的直接复用）。
pub fn select_installed(for_dark: bool) {
    INSTALLED.with(|cell| {
        let library = &mut *cell.borrow_mut();
        if library.for_dark == for_dark && library.loaded {
            return;
        }
        let set = &library.sets[usize::from(for_dark)];
        library.for_dark = for_dark;
        library.items = set.items.clone();
        library.loaded = set.loaded;
        library.loading = set.loading;
        library.error = set.error.clone();
        library.applied_id = set.applied_id;
    });
}

/// 把当前清单写回它所属主题的缓存。
pub fn store_installed(for_dark: bool, items: Vec<ChatBackgroundView>, error: Option<String>) {
    INSTALLED.with(|cell| {
        let library = &mut *cell.borrow_mut();
        let set = &mut library.sets[usize::from(for_dark)];
        set.items = items;
        set.loaded = true;
        set.loading = false;
        set.error = error;
        if library.for_dark == for_dark {
            library.items = set.items.clone();
            library.loaded = set.loaded;
            library.loading = set.loading;
            library.error = set.error.clone();
        }
    });
}

/// 切换账号：已安装背景清单与默认背景都是 TDLib 账户级状态，不能带到新账号。
pub fn reset_account_state() {
    INSTALLED.with(|cell| *cell.borrow_mut() = InstalledBackgrounds::default());
    DEFAULT_BACKGROUND.with(|cell| *cell.borrow_mut() = DefaultBackgrounds::default());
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

// ── 内置默认壁纸（Telegram 官方默认）────────────────────────────────────

/// Telegram 官方默认对话背景的图案文档（与 Telegram Desktop 的
/// `Resources/art/background.tgv` 相同；Android / Web 的 `default_pattern.svg`
/// 也是同一张 1440×2960 doodle）。走 `assets::bytes`，Android 从 APK 里读。
pub const BUNDLED_PATTERN_PATH: &str = "assets/wallpapers/default_pattern.tgv";

/// 内置浅色 / 深色默认壁纸的视图模型。
///
/// 取值与 Telegram Web 内置主题（`DEFAULT_THEME.settings`）一致：
/// - 浅色（baseThemeClassic）：`#dbddbb / #6ba587 / #d5d88d / #88b884`，强度 50；
/// - 深色（baseThemeNight）：`#fec496 / #dd6cb9 / #962fbf / #4f5bd5`，强度 -50
///   （负号 = 反色图案，对应 TDLib 的 `is_inverted`，强度取绝对值 50）。
///
/// 两者共用同一张图案；没有 TDLib 的 file_id，文档路径指向内置的 TGV 资源
/// （见 `ui::components::chat_background` 的虚拟文档读取）。
pub fn bundled_default(dark: bool) -> &'static ChatBackgroundView {
    static VIEWS: std::sync::OnceLock<[ChatBackgroundView; 2]> = std::sync::OnceLock::new();
    let views = VIEWS.get_or_init(|| [builtin_default_view(false), builtin_default_view(true)]);
    &views[usize::from(dark)]
}

fn builtin_default_view(dark: bool) -> ChatBackgroundView {
    let rgb = |v: u32| Rgb::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
    let colors = if dark {
        vec![rgb(0xfec496), rgb(0xdd6cb9), rgb(0x962fbf), rgb(0x4f5bd5)]
    } else {
        vec![rgb(0xdbddbb), rgb(0x6ba587), rgb(0xd5d88d), rgb(0x88b884)]
    };
    ChatBackgroundView {
        // 负 id：和 TDLib 的云端背景（正数）区分开；两个主题的缓存签名也各算一份。
        id: if dark { -2 } else { -1 },
        name: String::new(),
        is_default: false,
        is_dark: dark,
        kind: BackgroundKind::Pattern {
            fill: BackgroundFill::Freeform(colors),
            intensity: 50,
            inverted: dark,
            is_moving: false,
        },
        dark_theme_dimming: 0,
        thumb: None,
        file_id: 0,
        local_path: Some(PathBuf::from(BUNDLED_PATTERN_PATH)),
        mime: TGWALL_PATTERN_MIME.to_string(),
    }
}
