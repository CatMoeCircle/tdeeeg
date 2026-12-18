//! 行模型与状态：PickerState、动作 / 选项契约、皮肤弹层状态与虚拟化行表。
//!
//! `build_rows` 把最近使用、各分类与自定义 emoji 摊平成带高度的行，供绘制侧虚拟化。

use std::collections::HashSet;
use std::time::{Duration, Instant};

use eframe::egui::{Rect, Ui, Vec2};

use crate::data::emoji::{self, EmojiCategory, EmojiRef};

use super::media_contract::{self, MediaAction};
use super::metrics::{
    CustomEmoji, CustomEmojiGroup, Host, COLUMNS, MAX_RECENT, PANEL_PADDING, TITLE_HEIGHT,
};

/// Extension point for TDLib thumbnails, texture caches, or any egui drawing.
pub trait CustomEmojiRenderer {
    /// 返回 true 表示已画出像素；false 时 picker 画骨架（面板里不用 fallback 字形顶替）。
    fn paint(&self, ui: &Ui, emoji: &CustomEmoji, rect: Rect) -> bool;

    /// 滚动途中：只画已缓存的纹理（TGS 冻结当前帧），不登记缺失、不排下载。
    /// 默认退回 paint，宿主实现可覆盖成「只读缓存」。
    fn paint_cached(&self, ui: &Ui, emoji: &CustomEmoji, rect: Rect) -> bool {
        self.paint(ui, emoji, rect)
    }
}

/// Read-only resources supplied by the host each frame.
#[derive(Default)]
pub struct PickerOptions<'a> {
    pub custom_renderer: Option<&'a dyn CustomEmojiRenderer>,
    pub loading: bool,
    /// Overrides inline panel size. Overlay placement is computed separately.
    pub panel_size: Option<Vec2>,
    /// Chat message bounds, used only by the Composer overlay.
    pub composer_bounds: Option<Rect>,
    /// Emit Action::LoadMore when a custom-emoji list reaches the bottom.
    pub load_more: bool,
    /// 贴纸 / GIF pane 的数据（由宿主维护）；只有 Composer host 会画这两个 pane。
    pub media: Option<&'a media_contract::MediaPaneState>,
    /// 贴纸 / GIF 格的本地文件渲染器；只对 MediaCache::Ready 的格子调用。
    pub media_renderer: Option<&'a dyn media_contract::MediaTileRenderer>,
    /// 移动端（窄窗 / Android）：Composer 选择器画成贴底的圆角抽屉，网格宽度跟随实际面板宽度。
    pub mobile: bool,
}

/// Events for the host to apply. Business side effects remain outside this module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Select { host: Host, value: EmojiRef },
    ClearStatus { host: Host },
    Search { generation: u64, query: String },
    Category { category: EmojiCategory },
    SkinTone { tone: u8 },
    ClearRecent,
    LoadMore,
    Close,
}

/// Remote search results. Stale generations are ignored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResults {
    pub generation: u64,
    pub unicode: Vec<EmojiRef>,
    pub custom: Vec<EmojiRef>,
}

#[derive(Debug, Clone)]
pub(super) struct SkinPopover {
    pub(super) emoji: String,
    pub(super) anchor: Rect,
}

/// 导航跳转的滚动时长：胶囊 / 分类点击后按缓动滚到目标，而不是瞬移。
pub(super) const SCROLL_ANIM_DURATION: Duration = Duration::from_millis(260);
/// 滚动停下后延迟这么久才给新区域排下载 / 补拉分组：滚过去的格子不触发。
pub(super) const SCROLL_SETTLE_DELAY: Duration = Duration::from_millis(140);

/// 一段从 from 到 to 的缓动滚动；每帧读取当前偏移，结束后报告完成。
#[derive(Debug, Clone, Copy)]
pub(super) struct ScrollAnim {
    from: f32,
    to: f32,
    started: Instant,
}

impl ScrollAnim {
    pub(super) fn new(from: f32, to: f32, now: Instant) -> Self {
        Self {
            from,
            to,
            started: now,
        }
    }

    /// 返回 (当前偏移, 是否还在动画中)。
    pub(super) fn offset(&self, now: Instant) -> (f32, bool) {
        let total = SCROLL_ANIM_DURATION.as_secs_f32().max(0.001);
        let t = ((now - self.started).as_secs_f32() / total).clamp(0.0, 1.0);
        if t >= 1.0 {
            return (self.to, false);
        }
        // ease-out cubic：起步快、收尾稳，符合 Telegram 的跳转手感。
        let eased = 1.0 - (1.0 - t).powi(3);
        (self.from + (self.to - self.from) * eased, true)
    }
}

/// 展开动画：选择器从胶囊矩形长到最终面板。
#[derive(Debug, Clone, Copy)]
pub struct OpenAnim {
    pub started: Instant,
    /// 起点矩形（见证过的那颗胶囊，屏幕坐标）。
    pub from: Rect,
}

/// 展开动画时长（220ms）。
pub const OPEN_ANIM: Duration = Duration::from_millis(220);

/// Picker-owned UI state. The host normally keeps one instance while open.
#[derive(Debug, Clone)]
pub struct PickerState {
    pub host: Host,
    pub anchor: Option<Rect>,
    pub query: String,
    pub category: EmojiCategory,
    pub skin_tone: u8,
    pub recent: Vec<EmojiRef>,
    pub custom_groups: Vec<CustomEmojiGroup>,
    pub selected: Vec<EmojiRef>,
    pub generation: u64,
    pub loading: bool,
    pub scroll_offset: f32,
    pub content_height: f32,
    pub viewport_height: f32,
    pub last_panel_rect: Option<Rect>,
    /// 会话限定的反应集（频道 `chatAvailableReactionsSome`）：
    /// `Some(list)` 时只允许选这些 emoji，其它格子不画 / 点了不生效。
    /// `None` = 不限制（群 / 私聊 / 普通 emoji 面板）。
    pub allowed_reactions: Option<Vec<String>>,
    /// TDLib `availableReactions.allow_custom_emoji`：能否用自定义（TGS）emoji 回应。
    ///
    /// `None` = 还没问到 / 非反应 host；`Some(false)` = 频道等明确不允许 ——
    /// 此时选择器里**不能**再出现自定义 emoji 分组（实际运行频道底部冒出动态 emoji）。
    pub allow_custom_emoji: Option<bool>,
    /// 展开动画起点（从回应胶囊展开时设置）。
    pub open_anim: Option<OpenAnim>,
    /// 展开面板第一组：getMessageAvailableReactions 的 top_reactions（全部 TGS）。
    pub reaction_top: Vec<String>,
    /// 展开面板第二组：recent_reactions（受限会话不用）。
    pub reaction_recent: Vec<String>,
    pub(super) query_changed_at: Option<Instant>,
    pub(super) pending_scroll: Option<f32>,
    /// 表情网格的导航跳转动画。
    pub(super) scroll_anim: Option<ScrollAnim>,
    /// 表情网格滚动停下后的静默截止时间（之前不排下载、不补拉）。
    pub(super) scroll_settle_at: Option<Instant>,
    pub(super) search_results: Option<SearchResults>,
    pub(super) skin_popover: Option<SkinPopover>,
    pub(super) skin_popover_rect: Option<Rect>,
    /// 贴纸 / GIF pane 的搜索输入（picker 自持，宿主不需要每帧回写）。
    pub(super) media_query: String,
    pub(super) media_query_changed_at: Option<Instant>,
    /// picker 内部产生的贴纸 / GIF 动作；宿主在 show_overlay 之后 take_media_actions 取走。
    pub(super) media_actions: Vec<MediaAction>,
    /// 上一帧真正画进可视区的分组 key（懒加载分组据此补拉 `getStickerSet`）。
    pub(super) media_visible_groups: Vec<String>,
    /// 上一帧真正画进可视区的缩略图 / 本体文件 id（宿主只给这些排下载）。
    pub(super) media_visible_thumbs: Vec<i32>,
    pub(super) media_visible_mains: Vec<i32>,
    /// 本帧画进可视区的合集胶囊封面 file id（只给这些排下载）。
    pub(super) media_visible_covers: Vec<i32>,
    /// 贴纸 / GIF 面板的胶囊跳转动画与滚动静默状态。
    pub(super) media_scroll_anim: Option<ScrollAnim>,
    pub(super) media_scroll_settle_at: Option<Instant>,
    pub(super) media_scroll_offset: f32,
    /// 本帧是否处于滚动中：滚过去的格子不激活渲染 / 下载 / 动画。
    pub(super) suppress_media: bool,
    /// 本帧面板的实际宽度（show_sized 写入）：移动端抽屉铺满屏幕，网格按真实宽度排，
    /// 不再固定用 Host::Composer 的 360pt。0 = 未开始绘制，回退 host.width()。
    pub(super) frame_width: f32,
}

impl PickerState {
    pub fn new(host: Host) -> Self {
        Self {
            host,
            anchor: None,
            query: String::new(),
            category: EmojiCategory::Recent,
            skin_tone: 0,
            recent: Vec::new(),
            custom_groups: Vec::new(),
            selected: Vec::new(),
            generation: 1,
            loading: false,
            scroll_offset: 0.0,
            content_height: 0.0,
            viewport_height: 0.0,
            last_panel_rect: None,
            allowed_reactions: None,
            allow_custom_emoji: None,
            open_anim: None,
            reaction_top: Vec::new(),
            reaction_recent: Vec::new(),
            query_changed_at: None,
            pending_scroll: None,
            scroll_anim: None,
            scroll_settle_at: None,
            search_results: None,
            skin_popover: None,
            skin_popover_rect: None,
            media_query: String::new(),
            media_query_changed_at: None,
            media_actions: Vec::new(),
            media_visible_groups: Vec::new(),
            media_visible_thumbs: Vec::new(),
            media_visible_mains: Vec::new(),
            media_visible_covers: Vec::new(),
            media_scroll_anim: None,
            media_scroll_settle_at: None,
            media_scroll_offset: 0.0,
            suppress_media: false,
            frame_width: 0.0,
        }
    }

    /// 当前绘制宽度：面板已分配时用实际宽（移动端铺满屏），否则回退 Host 约定宽。
    pub fn effective_width(&self) -> f32 {
        if self.frame_width > 0.5 {
            self.frame_width
        } else {
            self.host.width()
        }
    }

    pub fn with_anchor(mut self, anchor: Rect) -> Self {
        self.anchor = Some(anchor);
        self
    }

    pub fn set_anchor(&mut self, anchor: Option<Rect>) {
        self.anchor = anchor;
    }

    /// 反应选择器是否显示搜索框。
    ///
    /// 只有 allow_custom_emoji 为真才保留搜索框与分类栏（受限会话里两者一起收起）。
    /// 频道通常受限（反应只有几个），搜不搜都没有意义。
    pub fn shows_search(&self) -> bool {
        !matches!(self.host, Host::Reaction { .. }) || self.allow_custom_emoji == Some(true)
    }

    /// 是否显示分类栏（反应选择器按 allow_custom_emoji 决定）。
    pub fn shows_toolbar(&self) -> bool {
        self.host.shows_toolbar()
            || (matches!(self.host, Host::Reaction { .. }) && self.allow_custom_emoji == Some(true))
    }

    /// 受限频道：只允许这几个反应（`Some` 时选择器退化成平铺网格，
    /// 没有「最近使用」/ 分类 / 自定义 emoji）。
    pub fn restricted_reactions(&self) -> Option<&Vec<String>> {
        if matches!(self.host, Host::Reaction { .. }) {
            self.allowed_reactions.as_ref()
        } else {
            None
        }
    }

    /// 这个 host 能不能显示自定义（TGS）emoji。
    ///
    /// 既看 host 自身能力，也看 TDLib 的 `allow_custom_emoji`：
    /// 频道恒为 false；只判 host 会让频道底部冒出整段动态 emoji 分组。
    pub fn allows_custom_emoji(&self) -> bool {
        self.host.allows_custom() && self.allow_custom_emoji != Some(false)
    }

    /// 限定可选反应集（频道语境）。`None` = 不限制。
    pub fn set_allowed_reactions(&mut self, allowed: Option<Vec<String>>) {
        self.allowed_reactions = allowed;
    }

    /// 这个 emoji 在当前 host 下能不能选。
    ///
    /// 只有反应 host 会被会话的反应集限制；其它 host（输入框 / 资料状态 / 分组图标）
    /// 永远不受影响。
    pub fn allows(&self, value: &EmojiRef) -> bool {
        if !matches!(self.host, Host::Reaction { .. }) {
            return true;
        }
        // 自定义（TGS）emoji：要 TDLib 允许（allow_custom_emoji，频道恒 false）
        // 且会话没有限定成具体的一组 emoji（限定集里只列 emoji，自定义一律不放行）。
        if value.as_custom().is_some() {
            return self.allowed_reactions.is_none() && self.allows_custom_emoji();
        }
        let Some(allowed) = self.allowed_reactions.as_ref() else {
            return true;
        };
        match value.as_unicode() {
            Some(emoji) => allowed.iter().any(|item| item == emoji),
            None => false,
        }
    }

    pub fn set_recent(&mut self, recent: impl IntoIterator<Item = EmojiRef>) {
        self.recent = sanitize_recent(recent, self.host);
    }

    pub fn set_custom_groups(&mut self, groups: Vec<CustomEmojiGroup>) {
        self.custom_groups = groups;
    }

    pub fn set_selected(&mut self, selected: Vec<EmojiRef>) {
        self.selected = selected;
    }

    pub fn set_loading(&mut self, loading: bool) {
        self.loading = loading;
    }

    pub fn set_query(&mut self, query: impl Into<String>) {
        let query = query.into();
        if self.query == query {
            return;
        }
        self.query = query;
        self.generation = self.generation.wrapping_add(1).max(1);
        self.query_changed_at = (!self.query.trim().is_empty()).then(Instant::now);
        self.search_results = None;
        self.skin_popover = None;
        self.scroll_offset = 0.0;
        self.pending_scroll = Some(0.0);
    }

    pub fn apply_search_results(&mut self, results: SearchResults) {
        if results.generation == self.generation {
            self.search_results = Some(results);
        }
    }

    pub fn clear_search_results(&mut self) {
        self.search_results = None;
    }

    pub fn clear_recent(&mut self) {
        self.recent.clear();
    }

    /// Update in-memory recents. Persist the same value from Action::Select.
    pub fn remember(&mut self, value: EmojiRef) {
        if !value.is_valid() {
            return;
        }
        self.recent.retain(|item| item != &value);
        self.recent.insert(0, value);
        self.recent.truncate(MAX_RECENT);
    }

    pub fn selected_value(&self, base: &str, supports_skin: bool) -> EmojiRef {
        if supports_skin && self.skin_tone != 0 {
            EmojiRef::Unicode(emoji::with_skin_tone(base, self.skin_tone))
        } else {
            EmojiRef::Unicode(base.to_owned())
        }
    }

    pub fn skin_popover_open(&self) -> bool {
        self.skin_popover.is_some()
    }

    /// 取走本帧贴纸 / GIF pane 产生的动作。
    ///
    /// 不塞进 Action 枚举：Action 是四个 host 共享的动作契约，加变体会让
    /// profile / reaction 的 exhaustive match 全部失效；媒体 pane 只有 Composer
    /// 会显示，宿主在 show_overlay 后单独 drain 即可。
    pub fn take_media_actions(&mut self) -> Vec<MediaAction> {
        std::mem::take(&mut self.media_actions)
    }

    /// 上一帧可见的贴纸 / GIF 范围：分组 key + 缩略图 / 本体文件 id。
    ///
    /// 宿主只用它给可见格子排下载、给可见的懒加载分组补拉贴纸集；
    /// 整目录几百张贴纸一次性入队会把下载队列堵满，缩略图反而最后才到。
    pub fn media_visible(&self) -> (&[String], &[i32], &[i32]) {
        (
            &self.media_visible_groups,
            &self.media_visible_thumbs,
            &self.media_visible_mains,
        )
    }

    /// 面板当前是否在滚动 / 跳转动画中。
    ///
    /// 滚动途中 picker 不登记可见格子；宿主必须据此撤掉旧位置的下载排队，
    /// 等停下来（settle）后再按新视口重新入队——否则旧位置的几百张小图
    /// 会把 TDLib 的下载队列占满，停下来的区域反而一直不出图。
    pub fn media_is_scrolling(&self) -> bool {
        self.suppress_media
    }

    /// 上一帧可见的合集胶囊封面 file id（离屏胶囊的封面不下）。
    pub fn media_visible_covers(&self) -> &[i32] {
        &self.media_visible_covers
    }

    /// 自定义 emoji 组的签名（非空组数 / 总 emoji 数）：宿主数据变化时才重建。
    ///
    /// 贴纸集是分页加载的，picker 打开时只拿到第一批；后续 LoadMore 补进来的组
    /// 必须靠这个签名变化推回 picker，否则滚到底也看不到新的自定义 emoji。
    pub fn custom_groups_signature(&self) -> (usize, usize) {
        self.custom_groups
            .iter()
            .filter(|group| !group.emoji.is_empty())
            .fold((0usize, 0usize), |(groups, emojis), group| {
                (groups + 1, emojis + group.emoji.len())
            })
    }

    /// 表情网格是否正在滚动（动画中，或刚停下还没过静默期）。
    pub(super) fn scrolling(&self, now: Instant) -> bool {
        self.scroll_anim.is_some() || self.scroll_settle_at.is_some_and(|at| now < at)
    }

    /// 贴纸 / GIF 面板是否正在滚动。
    pub(super) fn media_scrolling(&self, now: Instant) -> bool {
        self.media_scroll_anim.is_some() || self.media_scroll_settle_at.is_some_and(|at| now < at)
    }

    /// 静默期到点就清掉；返回 true 表示本帧可以恢复加载。
    pub(super) fn clear_expired_scroll_settle(&mut self, now: Instant) -> bool {
        if self.scroll_settle_at.is_some_and(|at| now >= at) {
            self.scroll_settle_at = None;
        }
        self.scroll_settle_at.is_none()
    }

    pub(super) fn clear_expired_media_scroll_settle(&mut self, now: Instant) -> bool {
        if self.media_scroll_settle_at.is_some_and(|at| now >= at) {
            self.media_scroll_settle_at = None;
        }
        self.media_scroll_settle_at.is_none()
    }
}

fn sanitize_recent(values: impl IntoIterator<Item = EmojiRef>, host: Host) -> Vec<EmojiRef> {
    let mut seen = HashSet::new();
    values
        .into_iter()
        .filter(|value| {
            value.is_valid()
                && match value {
                    EmojiRef::Unicode(_) => host.allows_static(),
                    EmojiRef::Custom(_) => host.allows_custom(),
                }
        })
        .filter(|value| seen.insert(value.key()))
        .take(MAX_RECENT)
        .collect()
}

#[derive(Debug, Clone)]
pub(super) struct Tile {
    pub(super) value: EmojiRef,
    pub(super) skin: bool,
}

#[derive(Debug, Clone)]
pub(super) enum RowKind {
    Clear,
    Title(String),
    Items(Vec<Tile>),
    Empty,
    /// 区块内的说明文字（空态，例如「还没有最近使用」），整行居中。
    Notice(String),
}

#[derive(Debug, Clone)]
pub(super) struct Row {
    pub(super) kind: RowKind,
    pub(super) height: f32,
}

#[derive(Debug, Clone)]
pub(super) struct RowModel {
    pub(super) rows: Vec<Row>,
    pub(super) category_starts: Vec<(EmojiCategory, f32)>,
    pub(super) custom_start: Option<f32>,
    pub(super) height: f32,
}

pub(super) fn grid_pitch(width: f32) -> f32 {
    ((width - PANEL_PADDING * 2.0) / COLUMNS as f32).max(24.0)
}

fn category_title(category: EmojiCategory) -> String {
    let (en, zh) = match category {
        EmojiCategory::Recent => ("RecentStickers", "最近使用"),
        EmojiCategory::SmileysPeople => ("Emoji1", "表情与人物"),
        EmojiCategory::AnimalsNature => ("Emoji2", "动物与自然"),
        EmojiCategory::FoodDrink => ("Emoji3", "食物与饮品"),
        EmojiCategory::Activities => ("Emoji4", "活动"),
        EmojiCategory::TravelPlaces => ("Emoji5", "旅行与地点"),
        EmojiCategory::Objects => ("Emoji6", "物品"),
        EmojiCategory::Symbols => ("Emoji7", "符号"),
        EmojiCategory::Flags => ("Emoji8", "旗帜"),
    };
    // 分类名在 zh-hans 语言包里有语言包 key（RecentStickers / Emoji2 …），
    // 先按中文原文反查，找不到再退回英文 key、最后用中文原文兜底。
    let translated = crate::i18n::tr_own(zh);
    if translated != zh {
        return translated;
    }
    crate::i18n::tr(en, zh)
}

fn tile_from_ref(state: &PickerState, value: EmojiRef) -> Option<Tile> {
    match value {
        EmojiRef::Unicode(text) => {
            if !state.host.allows_static() || !emoji::is_renderable(&text) {
                return None;
            }
            let base = emoji::strip_skin_tone(&text);
            let skin = emoji::find(&base)
                .map(|entry| entry.skin_tone)
                .unwrap_or(false);
            Some(Tile {
                value: EmojiRef::Unicode(text),
                skin,
            })
        }
        EmojiRef::Custom(id) => {
            if !state.allows_custom_emoji() {
                return None;
            }
            Some(Tile {
                value: EmojiRef::Custom(id),
                skin: false,
            })
        }
    }
}

fn tile_from_entry(entry: &emoji::EmojiEntry, tone: u8) -> Tile {
    Tile {
        value: EmojiRef::Unicode(entry.with_skin_tone(tone)),
        skin: entry.skin_tone,
    }
}

fn push_row(rows: &mut Vec<Row>, y: &mut f32, kind: RowKind, height: f32) {
    rows.push(Row { kind, height });
    *y += height;
}

fn push_tiles(rows: &mut Vec<Row>, y: &mut f32, tiles: Vec<Tile>, pitch: f32) {
    for chunk in tiles.chunks(COLUMNS) {
        push_row(rows, y, RowKind::Items(chunk.to_vec()), pitch);
    }
}

/// 「最近」空态行高：`py-6` + 一行 text-sm。
const RECENT_EMPTY_HEIGHT: f32 = 52.0;

pub(super) fn build_rows(state: &PickerState) -> RowModel {
    let pitch = grid_pitch(state.effective_width());
    let mut rows = Vec::new();
    let mut category_starts = Vec::new();
    let mut custom_start = None;
    let mut y = 0.0;

    let query = state.query.trim();
    if !query.is_empty() {
        let needle = query.to_lowercase();
        let mut tiles = Vec::new();
        let mut seen = HashSet::new();

        if state.host.allows_static() {
            for entry in emoji::search(query, None, 0) {
                if seen.insert(entry.emoji.clone()) {
                    tiles.push(tile_from_entry(entry, state.skin_tone));
                }
            }
        }
        if let Some(results) = state
            .search_results
            .as_ref()
            .filter(|results| results.generation == state.generation)
        {
            for value in &results.unicode {
                if seen.insert(value.key()) {
                    if let Some(tile) = tile_from_ref(state, value.clone()) {
                        tiles.push(tile);
                    }
                }
            }
            for value in &results.custom {
                if seen.insert(value.key()) {
                    if let Some(tile) = tile_from_ref(state, value.clone()) {
                        tiles.push(tile);
                    }
                }
            }
        }
        if state.allows_custom_emoji() {
            for group in &state.custom_groups {
                for item in &group.emoji {
                    if group.title.to_lowercase().contains(&needle)
                        || item.label.to_lowercase().contains(&needle)
                    {
                        if seen.insert(EmojiRef::Custom(item.id).key()) {
                            if let Some(tile) = tile_from_ref(state, EmojiRef::Custom(item.id)) {
                                tiles.push(tile);
                            }
                        }
                    }
                }
            }
        }
        // 反应选择器搜索同样要收敛到会话允许的集合（否则搜出点了无效的 emoji）。
        if matches!(state.host, Host::Reaction { .. }) {
            tiles.retain(|tile| state.allows(&tile.value));
        }
        if tiles.is_empty() {
            push_row(&mut rows, &mut y, RowKind::Empty, pitch);
        } else {
            push_tiles(&mut rows, &mut y, tiles, pitch);
        }
        return RowModel {
            rows,
            category_starts,
            custom_start,
            height: y,
        };
    }

    if matches!(state.host, Host::Status) {
        push_row(&mut rows, &mut y, RowKind::Clear, pitch);
    }

    // 受限频道（chatAvailableReactionsSome）：整个选择器退化成**平铺网格**，
    // 只放服务端允许的反应。没有「最近使用」、没有分类、没有自定义 emoji ——
    // 受限频道不显示自定义分组，
    // 初始内容使用服务端允许的完整列表。
    if let Some(allowed) = state.restricted_reactions() {
        let tiles: Vec<Tile> = allowed
            .iter()
            .filter_map(|emoji| tile_from_ref(state, EmojiRef::Unicode(emoji.clone())))
            .collect();
        if tiles.is_empty() {
            push_row(
                &mut rows,
                &mut y,
                RowKind::Notice(crate::i18n::tr(
                    "emojiPanel.noAvailableReactions",
                    "这个会话没有可用的回应",
                )),
                RECENT_EMPTY_HEIGHT,
            );
        } else {
            push_tiles(&mut rows, &mut y, tiles, pitch);
        }
        return RowModel {
            rows,
            category_starts,
            custom_start,
            height: y,
        };
    }

    // 不受限的反应 host（群 / 私聊，允许任意回应）：只列 TDLib 给的 top / recent 两组，
    // 每格都是 getEmojiReaction 的 TGS 动画 —— **不列普通 unicode emoji**。
    if matches!(state.host, Host::Reaction { .. }) {
        let mut groups = 0;
        for (title, list) in [
            (
                crate::i18n::tr("ReactionTop", "常用回应"),
                &state.reaction_top,
            ),
            (
                crate::i18n::tr("RecentStickers", "最近使用"),
                &state.reaction_recent,
            ),
        ] {
            let tiles: Vec<Tile> = list
                .iter()
                .map(|emoji| Tile {
                    value: EmojiRef::Unicode(emoji.clone()),
                    skin: false,
                })
                .collect();
            if tiles.is_empty() {
                continue;
            }
            groups += 1;
            push_row(&mut rows, &mut y, RowKind::Title(title), TITLE_HEIGHT);
            push_tiles(&mut rows, &mut y, tiles, pitch);
        }
        if groups == 0 {
            push_row(
                &mut rows,
                &mut y,
                RowKind::Notice(crate::i18n::tr(
                    "emojiPanel.noAvailableReactions",
                    "这个会话没有可用的回应",
                )),
                RECENT_EMPTY_HEIGHT,
            );
        }
    } else if state.host.allows_static() {
        let recent: Vec<Tile> = state
            .recent
            .iter()
            .filter(|value| state.allows(value))
            .filter_map(|value| tile_from_ref(state, value.clone()))
            .collect();
        // 「最近」区块一直存在：没有记录时给一行空态文案，而不是整块消失。
        category_starts.push((EmojiCategory::Recent, y));
        push_row(
            &mut rows,
            &mut y,
            RowKind::Title(category_title(EmojiCategory::Recent)),
            TITLE_HEIGHT,
        );
        if recent.is_empty() {
            push_row(
                &mut rows,
                &mut y,
                RowKind::Notice(crate::i18n::tr("emojiPanel.noRecent", "还没有最近使用")),
                RECENT_EMPTY_HEIGHT,
            );
        } else {
            push_tiles(&mut rows, &mut y, recent, pitch);
        }
    }

    // 非反应 host：完整 emoji 分类（输入框 / 资料页状态 / 分组图标）。
    if state.host.allows_static() && !matches!(state.host, Host::Reaction { .. }) {
        for category in EmojiCategory::all().iter().copied() {
            if category.is_recent() {
                continue;
            }
            category_starts.push((category, y));
            push_row(
                &mut rows,
                &mut y,
                RowKind::Title(category_title(category)),
                TITLE_HEIGHT,
            );
            let tiles: Vec<Tile> = emoji::category_entries(category)
                .into_iter()
                .map(|entry| tile_from_entry(entry, state.skin_tone))
                .collect();
            if tiles.is_empty() {
                push_row(&mut rows, &mut y, RowKind::Empty, pitch);
            } else {
                push_tiles(&mut rows, &mut y, tiles, pitch);
            }
        }
    }

    if state.allows_custom_emoji() {
        for group in &state.custom_groups {
            if group.emoji.is_empty() {
                continue;
            }
            if custom_start.is_none() {
                custom_start = Some(y);
            }
            push_row(
                &mut rows,
                &mut y,
                RowKind::Title(group.title.clone()),
                TITLE_HEIGHT,
            );
            let tiles = group
                .emoji
                .iter()
                .filter_map(|item| tile_from_ref(state, EmojiRef::Custom(item.id)))
                .collect();
            push_tiles(&mut rows, &mut y, tiles, pitch);
        }
    }

    if rows.is_empty() {
        push_row(&mut rows, &mut y, RowKind::Empty, pitch);
    }

    RowModel {
        rows,
        category_starts,
        custom_start,
        height: y,
    }
}
