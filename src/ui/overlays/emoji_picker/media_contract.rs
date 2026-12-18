//! 贴纸 / GIF 面板契约：数据类型、动作枚举、纯布局与视觉优先级判定。

use eframe::egui::{Pos2, Rect, Ui, Vec2};

use super::metrics::{Host, PANEL_PADDING};

/// Composer 的贴纸 / GIF tab；其它 host 不显示这两个 pane。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaPane {
    Sticker,
    Gif,
}

/// 单个媒体格的文件格式，决定 host 渲染器走哪条管线。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaFormat {
    /// TGS 动画贴纸（lottie-player）。
    Tgs,
    /// WebP 静态贴纸（image 解码）。
    Webp,
    /// WebM 视频贴纸。
    Webm,
    /// GIF / MP4 动图（saved animations）。
    Gif,
}

/// 本地文件状态，直接映射 TDLib
/// `file.local.is_downloading_completed` + `file.local.path`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaCache {
    Missing,
    Downloading,
    /// 已下载且通过内容校验的本地路径（host 自己持有纹理/播放器）。
    Ready(String),
    /// 下载失败（调度器退避重试中）：格子必须画失败占位，不能假装有内容。
    Failed,
}

/// `getInstalledStickerSets` / `getTrendingStickerSets` 的一项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StickerSetContract {
    /// `stickerSetInfo.id`。
    pub id: i64,
    pub title: String,
    /// set 的代表 emoji，renderer/tab 缩略图不可用时的兜底字形。
    pub emoji: String,
    pub installed: bool,
    /// 封面贴纸（顶部圆形胶囊画它）；None = 没封面，退回 `emoji` 字形。
    pub cover: Option<StickerContract>,
    /// 集合含会员贴纸（`trendingStickerSets.is_premium` 或封面贴纸带 `premium_animation`）：
    /// 非会员在胶囊上看到锁标，点击要提示订阅。
    pub premium: bool,
}

/// 贴纸面板里一个分组的数据来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StickerGroupKind {
    /// `getFavoriteStickers`：收藏。
    Favorites,
    /// `getRecentStickers(is_attached = false)`：最近使用。
    Recent,
    /// `getInstalledStickerSets(stickerTypeRegular)` 里的一个集合。
    Installed,
    /// 群组贴纸包（`supergroupFullInfo.sticker_set_id`）。
    Group,
}

/// 贴纸面板的一个分组：收藏 / 最近 / 每个已安装集合 / 群组贴纸包。
///
/// 顶部胶囊与滚动分组共用 `key`；`lazy` 为真表示贴纸还没拉全，宿主在
/// 滚到该分组（或点了胶囊）时补发 `getStickerSet`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StickerGroupContract {
    /// 稳定 key：`favorite` / `recent` / `set:<id>` / `group`。
    pub key: String,
    /// 顶部胶囊与分组标题的文案（宿主本地化好后给出）。
    pub title: String,
    /// 集合 id；收藏 / 最近这类虚拟分组为 0。
    pub set_id: i64,
    pub kind: StickerGroupKind,
    /// 已加载到的贴纸；`lazy` 时可能只有封面（`covers`）。
    pub stickers: Vec<StickerContract>,
    /// `stickerSetInfo.size`：还没加载时胶囊与标题仍能显示总数。
    pub size: usize,
    /// 还没拉完整：滚到该分组时宿主补拉。
    pub lazy: bool,
}

/// `getStickerSet` 里的一项贴纸。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StickerContract {
    pub set_id: i64,
    /// `sticker.sticker.id`：downloadFile / updateFile 的身份。
    pub file_id: i32,
    /// `sticker.emoji`：未下载时的回退字形。
    pub emoji: String,
    pub format: MediaFormat,
    pub cache: MediaCache,
    /// `stickerFullTypeCustomEmoji.custom_emoji_id`；regular set 为 None。
    pub custom_emoji_id: Option<i64>,
    /// 贴纸宽高：sendSticker 的 inputSticker 需要。
    pub width: u32,
    pub height: u32,
    /// 缩略图文件 id（0 = 没有）：WebM 无帧解码时退回它。
    pub thumbnail_file_id: i32,
    /// 缩略图的本地状态。
    pub thumb: MediaCache,
    /// 是否已在「收藏」（getFavoriteStickers）里：右键菜单的勾选态用它。
    pub is_favorite: bool,
    /// 会员贴纸：`stickerFullTypeRegular.premium_animation` 非空时只有 Premium 能用。
    pub premium: bool,
}

/// `getSavedAnimations` / `searchAnimations` 的一项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GifContract {
    /// 动图本体 file id：sendAnimation 与 downloadFile 用它。
    pub file_id: i32,
    /// 预览缩略图 file id（0 = 没有，退回本体）。MP4 本体没有帧解码管线，
    /// 格子里只画缩略图（JPEG/WebP）；没有缩略图时诚实画占位。
    pub thumbnail_file_id: i32,
    pub width: u32,
    pub height: u32,
    /// 动图时长（秒）：inputAnimation.duration 需要。
    pub duration: i32,
    /// 预览图（缩略图优先）的本地缓存状态。
    pub cache: MediaCache,
    /// 是否已在「已保存动图」（getSavedAnimations）里：★ 角标与右键菜单用它。
    pub is_saved: bool,
}

/// host 侧渲染器：把已下载文件画进 tile。`rect` 是格子内容区，实现方
/// 自行等比缩放/裁切；只应画 `MediaCache::Ready` 的元素，其余状态由
/// picker 画占位（不阻塞滚动）。
pub trait MediaTileRenderer {
    /// 返回 false 表示这个文件渲染不了（例如 WebM 没有帧管线且无缩略图），
    /// picker 会画占位，不静默留白。
    fn paint_sticker(&self, ui: &Ui, sticker: &StickerContract, rect: Rect) -> bool;
    fn paint_gif(&self, ui: &Ui, gif: &GifContract, rect: Rect) -> bool;

    /// 滚动途中：只画已经缓存好的纹理，不推进动画 / 不解码 / 不触发下载。
    /// 返回 false 时调用方继续画骨架；默认实现不画。
    fn paint_sticker_cached(&self, _ui: &Ui, _sticker: &StickerContract, _rect: Rect) -> bool {
        false
    }

    fn paint_gif_cached(&self, _ui: &Ui, _gif: &GifContract, _rect: Rect) -> bool {
        false
    }
}

/// picker 返回给 host 的动作；host 在现有 `handle_emoji_action` 旁处理。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaAction {
    /// Composer tab 切换：None = 表情，Sticker/Gif = 对应pane。
    ShowPane(Option<MediaPane>),
    SelectSticker {
        set_id: i64,
        file_id: i32,
    },
    SelectGif {
        file_id: i32,
    },
    OpenStickerSet {
        set_id: i64,
    },
    SearchGifs {
        generation: u64,
        query: String,
    },
    /// 贴纸右键菜单：收藏 / 取消收藏（宿主按当前状态取反）。
    ToggleFavoriteSticker {
        file_id: i32,
    },
    /// 贴纸右键菜单：从「最近」里删除。
    RemoveRecentSticker {
        file_id: i32,
    },
    /// GIF 右键菜单：加入 / 移出「已保存动图」（addSavedAnimation / removeSavedAnimation）。
    ToggleSavedGif {
        file_id: i32,
    },
    /// 贴纸 / GIF 搜索框内容变化：宿主防抖后发对应的 TDLib 搜索。
    SearchMedia {
        pane: MediaPane,
        query: String,
    },
    /// 非会员点了会员专属内容（会员贴纸 / 自定义表情 / 推荐包）：宿主弹订阅提示。
    PremiumRequired,
    /// 点顶部胶囊或滚到某个贴纸分组：宿主补拉 lazy 分组（getStickerSet）。
    OpenGroup {
        key: String,
    },
    LoadMore,
}

/// host-own 的 pane 状态，与 `PickerState` 并列；shared wiring 落地前
/// 就能单测数据模型。
#[derive(Debug, Clone, Default)]
pub struct MediaPaneState {
    pub pane: Option<MediaPane>,
    pub sticker_sets: Vec<StickerSetContract>,
    /// 贴纸面板的分组（收藏 / 最近 / 已安装 / 群组）；空时退回 `stickers` 平铺。
    pub sticker_groups: Vec<StickerGroupContract>,
    /// 顶部胶囊当前高亮的分组 key；None = 第一组。
    pub active_group: Option<String>,
    /// 自定义 emoji 合集（`getInstalledStickerSets(stickerTypeCustomEmoji)`），分类栏画圆形封面。
    pub custom_emoji_sets: Vec<StickerSetContract>,
    /// 推荐 emoji 合集（`getTrendingStickerSets`）：非会员带锁标。
    pub trending_sets: Vec<StickerSetContract>,
    /// 当前用户是否 Premium（`getMe().is_premium`）：决定锁标与点击拦截。
    pub premium_user: bool,
    /// 贴纸搜索请求是否在进行（画骨架，而不是直接画「未找到」）。
    pub sticker_searching: bool,
    pub active_set: Option<i64>,
    pub stickers: Vec<StickerContract>,
    pub gifs: Vec<GifContract>,
    pub gif_query: String,
    pub generation: u64,
    /// GIF 列表是否还有下一页（宿主分页后更新；picker 滚到底发 LoadMore）。
    pub gif_has_more: bool,
    /// GIF 搜索 / 推荐请求是否在进行（画骨架，而不是直接画「未找到」）。
    pub gif_searching: bool,
    pub loading: bool,
    pub scroll_offset: f32,
}

/// 单格最小 / 最大边长与间距（pt）。
pub const MEDIA_TILE_MIN: f32 = 56.0;
pub const MEDIA_TILE_MAX: f32 = 96.0;
pub const MEDIA_GAP: f32 = 4.0;

/// 面板宽度 → (列数, 单格边长)。列数下限 3（窄宿主不退化），格子
/// 上限 96pt（Composer 360 宽时不会过大）。
pub fn media_grid(width: f32) -> (usize, f32) {
    let inner = (width - PANEL_PADDING * 2.0).max(0.0);
    let columns = ((inner / (MEDIA_TILE_MIN + MEDIA_GAP)).floor() as usize).max(3);
    let tile = (inner - MEDIA_GAP * columns.saturating_sub(1) as f32) / columns as f32;
    (columns, tile.clamp(24.0, MEDIA_TILE_MAX))
}

/// GIF 固定两列（GifDrawer 的 grid-cols-2）。
pub const GIF_COLUMNS: usize = 2;

/// 贴纸 / GIF 网格的纯布局：虚拟化、命中区与单测共用同一份计算。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MediaGridLayout {
    pub columns: usize,
    pub tile: f32,
    pub gap: f32,
}

impl MediaGridLayout {
    pub fn for_pane(pane: MediaPane, width: f32) -> Self {
        match pane {
            MediaPane::Sticker => {
                let (columns, tile) = media_grid(width);
                Self {
                    columns,
                    tile,
                    gap: MEDIA_GAP,
                }
            }
            MediaPane::Gif => {
                let inner = (width - PANEL_PADDING * 2.0).max(0.0);
                let tile = ((inner - MEDIA_GAP) / GIF_COLUMNS as f32).max(24.0);
                Self {
                    columns: GIF_COLUMNS,
                    tile,
                    gap: MEDIA_GAP,
                }
            }
        }
    }

    pub fn row_height(&self) -> f32 {
        self.tile + self.gap
    }

    pub fn rows(&self, count: usize) -> usize {
        count.div_ceil(self.columns.max(1))
    }

    pub fn content_height(&self, count: usize) -> f32 {
        let rows = self.rows(count);
        if rows == 0 {
            0.0
        } else {
            rows as f32 * self.tile + (rows - 1) as f32 * self.gap
        }
    }

    /// index 号格子的矩形；origin 是滚动内容区左上角。
    pub fn tile_rect(&self, index: usize, origin: Pos2) -> Rect {
        let row = index / self.columns.max(1);
        let column = index % self.columns.max(1);
        Rect::from_min_size(
            Pos2::new(
                origin.x + PANEL_PADDING + column as f32 * (self.tile + self.gap),
                origin.y + row as f32 * self.row_height(),
            ),
            Vec2::splat(self.tile),
        )
    }
}

/// 媒体格视觉优先级：完整文件 > 缩略图 > 骨架 > 失败。
///
/// 加载中/未缓存必须是骨架（shimmer skeleton），不能用 emoji 字形顶替；
/// 文本内联 custom emoji 仍保留字形 fallback（文本排版塞不下骨架）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaTileVisual {
    /// 完整文件已就绪，renderer 画本体。
    Render,
    /// 本体未就绪但缩略图就绪：renderer 画真实缩略图（cover/crop）。
    Thumbnail,
    /// 还没下载 / 下载中 / 只有一端就绪：画 shimmer 骨架。
    Skeleton,
    /// 下载失败且没有可用缩略图：画失败占位。
    Failed,
}

pub fn sticker_visual(sticker: &StickerContract) -> MediaTileVisual {
    let primary = &sticker.cache;
    let thumb = &sticker.thumb;
    if matches!(primary, MediaCache::Ready(_)) {
        MediaTileVisual::Render
    } else if matches!(thumb, MediaCache::Ready(_)) {
        MediaTileVisual::Thumbnail
    } else if matches!(primary, MediaCache::Failed) || matches!(thumb, MediaCache::Failed) {
        MediaTileVisual::Failed
    } else {
        MediaTileVisual::Skeleton
    }
}

pub fn gif_visual(gif: &GifContract) -> MediaTileVisual {
    match &gif.cache {
        MediaCache::Ready(_) => MediaTileVisual::Render,
        MediaCache::Failed => MediaTileVisual::Failed,
        // gif.cache 指向缩略图（或没有缩略图时的本体）；没就绪就是骨架。
        MediaCache::Missing | MediaCache::Downloading => MediaTileVisual::Skeleton,
    }
}

impl MediaPaneState {
    /// tab 顺序固定：贴纸在前、GIF 在后；只有 Composer 有这两个 tab。
    pub fn available(host: Host) -> &'static [MediaPane] {
        match host {
            Host::Composer => &[MediaPane::Sticker, MediaPane::Gif],
            _ => &[],
        }
    }

    /// 切换 pane：host 不支持返回 false；重复选择不重置滚动。
    pub fn select(&mut self, host: Host, pane: MediaPane) -> bool {
        if !Self::available(host).contains(&pane) || self.pane == Some(pane) {
            return false;
        }
        self.pane = Some(pane);
        self.scroll_offset = 0.0;
        true
    }

    /// 只保留 `Ready` 的格子交给 renderer；Missing/Downloading 仍占位。
    pub fn ready_stickers(&self) -> impl Iterator<Item = (&StickerContract, &str)> {
        self.stickers
            .iter()
            .filter_map(|sticker| match &sticker.cache {
                MediaCache::Ready(path) => Some((sticker, path.as_str())),
                _ => None,
            })
    }

    pub fn ready_gifs(&self) -> impl Iterator<Item = (&GifContract, &str)> {
        self.gifs.iter().filter_map(|gif| match &gif.cache {
            MediaCache::Ready(path) => Some((gif, path.as_str())),
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_composer_hosts_have_sticker_gif_tabs() {
        assert_eq!(
            MediaPaneState::available(Host::Composer),
            &[MediaPane::Sticker, MediaPane::Gif]
        );
        for host in [Host::Status, Host::Reaction { message_id: 1 }, Host::Folder] {
            assert!(MediaPaneState::available(host).is_empty());
        }
    }

    #[test]
    fn selecting_pane_resets_scroll_and_rejects_unsupported_hosts() {
        let mut state = MediaPaneState {
            scroll_offset: 120.0,
            ..Default::default()
        };
        assert!(state.select(Host::Composer, MediaPane::Gif));
        assert_eq!(state.pane, Some(MediaPane::Gif));
        assert_eq!(state.scroll_offset, 0.0);
        assert!(!state.select(Host::Composer, MediaPane::Gif));
        assert!(!state.select(Host::Status, MediaPane::Sticker));
        assert_eq!(state.pane, Some(MediaPane::Gif));
    }

    #[test]
    fn media_grid_fits_panel_and_keeps_three_columns_minimum() {
        let (columns, tile) = media_grid(360.0);
        assert!(columns >= 3);
        assert!((24.0..=MEDIA_TILE_MAX).contains(&tile));
        let inner = 360.0 - PANEL_PADDING * 2.0;
        let used = tile * columns as f32 + MEDIA_GAP * (columns - 1) as f32;
        assert!(used <= inner + 0.01, "used {used} > inner {inner}");
        assert!(media_grid(120.0).0 >= 3);
    }

    #[test]
    fn ready_media_iterates_only_validated_entries() {
        let sticker = |file_id, cache| StickerContract {
            set_id: 1,
            file_id,
            emoji: "😀".into(),
            format: MediaFormat::Tgs,
            cache,
            custom_emoji_id: None,
            width: 512,
            height: 512,
            thumbnail_file_id: 0,
            thumb: MediaCache::Missing,
            is_favorite: false,
            premium: false,
        };
        let state = MediaPaneState {
            stickers: vec![
                sticker(1, MediaCache::Missing),
                sticker(2, MediaCache::Ready("/tmp/2.tgs".into())),
            ],
            gifs: vec![GifContract {
                file_id: 3,
                thumbnail_file_id: 0,
                width: 320,
                height: 180,
                duration: 2,
                cache: MediaCache::Ready("/tmp/3.mp4".into()),
                is_saved: false,
            }],
            ..Default::default()
        };
        let stickers = state.ready_stickers().collect::<Vec<_>>();
        assert_eq!(stickers.len(), 1);
        assert_eq!(stickers[0].0.file_id, 2);
        assert_eq!(stickers[0].1, "/tmp/2.tgs");
        assert_eq!(state.ready_gifs().count(), 1);
    }

    fn visual_sticker(cache: MediaCache, thumb: MediaCache) -> MediaTileVisual {
        let sticker = StickerContract {
            set_id: 1,
            file_id: 1,
            emoji: "😀".into(),
            format: MediaFormat::Tgs,
            cache,
            custom_emoji_id: None,
            width: 512,
            height: 512,
            thumbnail_file_id: 0,
            thumb,
            is_favorite: false,
            premium: false,
        };
        sticker_visual(&sticker)
    }

    #[test]
    fn loading_states_show_skeleton_not_a_stale_glyph() {
        assert_eq!(
            visual_sticker(MediaCache::Missing, MediaCache::Missing),
            MediaTileVisual::Skeleton
        );
        assert_eq!(
            visual_sticker(MediaCache::Downloading, MediaCache::Missing),
            MediaTileVisual::Skeleton
        );
        assert_eq!(
            visual_sticker(MediaCache::Downloading, MediaCache::Downloading),
            MediaTileVisual::Skeleton
        );
        assert_eq!(
            visual_sticker(MediaCache::Failed, MediaCache::Missing),
            MediaTileVisual::Failed
        );
    }

    #[test]
    fn ready_thumbnail_beats_unready_full_file() {
        assert_eq!(
            visual_sticker(
                MediaCache::Downloading,
                MediaCache::Ready("/tmp/t.jpg".into())
            ),
            MediaTileVisual::Thumbnail
        );
        assert_eq!(
            visual_sticker(MediaCache::Ready("/tmp/a.tgs".into()), MediaCache::Missing),
            MediaTileVisual::Render
        );
        let gif = |cache| GifContract {
            file_id: 1,
            thumbnail_file_id: 2,
            width: 320,
            height: 180,
            duration: 2,
            cache,
            is_saved: false,
        };
        assert_eq!(
            gif_visual(&gif(MediaCache::Missing)),
            MediaTileVisual::Skeleton
        );
        assert_eq!(
            gif_visual(&gif(MediaCache::Downloading)),
            MediaTileVisual::Skeleton
        );
        assert_eq!(
            gif_visual(&gif(MediaCache::Failed)),
            MediaTileVisual::Failed
        );
        assert_eq!(
            gif_visual(&gif(MediaCache::Ready("/tmp/t.jpg".into()))),
            MediaTileVisual::Render
        );
    }

    #[test]
    fn sticker_grid_layout_covers_every_tile_without_overflow() {
        let layout = MediaGridLayout::for_pane(MediaPane::Sticker, 360.0);
        assert!(layout.columns >= 3);
        for count in [1usize, 7, 8, 9, 40] {
            let rows = layout.rows(count);
            assert_eq!(rows, count.div_ceil(layout.columns));
            let height = layout.content_height(count);
            assert!(height > 0.0);
        }
        let origin = Pos2::new(0.0, 0.0);
        let first = layout.tile_rect(0, origin);
        let last = layout.tile_rect(layout.columns - 1, origin);
        assert!(first.left() >= PANEL_PADDING - 0.01);
        assert!(last.right() <= 360.0 - PANEL_PADDING + 0.01);
        let second_row = layout.tile_rect(layout.columns, origin);
        assert!(second_row.top() >= first.bottom() + layout.gap - 0.01);
    }

    #[test]
    fn gif_grid_is_two_columns_and_fits_panel() {
        let layout = MediaGridLayout::for_pane(MediaPane::Gif, 360.0);
        assert_eq!(layout.columns, GIF_COLUMNS);
        let inner = 360.0 - PANEL_PADDING * 2.0;
        let used = layout.tile * 2.0 + layout.gap;
        assert!(used <= inner + 0.01, "used {used} > inner {inner}");
        let origin = Pos2::new(0.0, 0.0);
        let last = layout.tile_rect(1, origin);
        assert!(last.right() <= 360.0 - PANEL_PADDING + 0.01);
    }
}
