//! 消息列表虚拟化：只布局 / 绘制视口附近的行，其余行按缓存高度留白。
//!
//! egui 是立即模式：`ScrollArea` 里的内容每帧都要重新布局一遍。会话往上翻过几页后
//! 消息会有几百上千条，全量重排会让帧时间随消息数线性增长（大对话打开、滚动、以及
//! 后台还有下载 / 补页时保持 60fps 重绘的场合都明显卡顿）。
//!
//! 这里按「行」（单条消息或整个相册）缓存上次量到的高度，只绘制视口上下各一段缓冲
//! 区内的行，跳过的行用 `Ui::add_space` 占位：
//! - 行高按会话分桶缓存；内容宽度变化不再整表作废（拖动分界线时宽度逐帧在变，
//!   整表作废会让上方留白和视口一起跳，见 [`RowWindow::show`] 里的说明）；
//! - 行高缓存带失效签名（正文长度、类型、回应、引用、分组 / 日期分隔等），
//!   内容变化后重新测量；
//! - 没量过的行用按内容类型估计的高度起步，估计误差只影响滚动条比例与上方留白，
//!   本帧画出来的行位置始终连续（留白与绘制窗口用同一份高度）；
//! - 跳转定位（`focus` 有值）期间退回全量绘制：目标行必须真的被画到，
//!   调用方 `scroll_to_rect` 才能拿到准确矩形。
//!
//! 不变量：`show()` 只绘制视口附近的行，但绘制出来的行与全量绘制完全一致——它复用
//! `super::row` / `super::album_row`，只把「哪些行需要画」挑出来。

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

use eframe::egui::{self, pos2, Pos2, Rect, Ui};

use crate::store::message::{MessageContent, MessageView, SendingState, Shape};
use crate::theme;

use super::jump::{self, UnreadMarker};
use super::motion::{self, EnterAnim};
use super::ton_transfer;
use super::{
    album_row, context_pos, day_index, is_group_start, row, set_avatar_radius, text_selection,
    Neighbors, RowOpts,
};

/// 视口上下各留的缓冲高度：滚动时提前画好下一屏，减少快速滑动时的露白。
const BUFFER: f32 = 400.0;
/// 单帧内容宽度变化超过这个量就按窗口缩放处理：未量过的行按宽度比例修正估计高度
/// （滚动条出现 / 消失约 8~10pt，不算变化）。
const WIDTH_TOLERANCE: f32 = 24.0;
/// 跳转目标还不在消息窗口里时，最多连续几帧退回全量绘制（约 0.4s @60fps）。
/// 超限后按普通虚拟化绘制，避免补页慢时每帧把整段历史重排一遍。
const FULL_FRAME_LIMIT: u8 = 24;
/// 每帧「列表形状」指纹最多抽样多少条消息：形状变化（行边界 / 分组 / 日期分隔）
/// 只需要知道有没有变，不需要逐条哈希全部字段（见 `shape_fingerprint` 与消息
/// 窗口上限 `app::chats` 的 `WINDOW_MAX` = 240）。
const SHAPE_SAMPLE: usize = 64;
/// 单行排版时给子 Ui 的测量上限：行内容仍可溢出，只用来避免 `available_size`
/// 变成无穷大（`row()` 遇到非有限尺寸会直接跳过本行）。
const ROW_MEASURE_MAX_HEIGHT: f32 = 20_000.0;

/// 一行消息（单条或整个相册）的缓存 key。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct RowKey {
    album: bool,
    id: i64,
}

/// 上一帧实际画出来的一行快照。删除动画靠它重建原气泡；只在「可见且签名变化」
/// 时复制消息，避免每帧 clone 整个列表。
#[derive(Clone)]
struct LineSnapshot {
    key: RowKey,
    sig: u64,
    local_top: f32,
    height: f32,
    width: f32,
    messages: Vec<MessageView>,
    prev: Option<MessageView>,
    next: Option<MessageView>,
    neighbor_stamp: u64,
    break_before: bool,
    break_after: bool,
    /// 气泡相对行左上角的矩形；服务消息等没有气泡时退回整行。
    bubble: Rect,
    outgoing: bool,
}

/// 新追加行的入场动画（只在布局的虚拟列表窗口内使用）。
#[derive(Clone, Copy)]
struct Entering {
    key: RowKey,
    anim: EnterAnim,
}

/// 已删除行的尘埃幽灵：不参与布局，只按内容坐标覆画，随滚动一起移动。
struct Ghost {
    line: LineSnapshot,
    start: f64,
    seed: u64,
}

#[derive(Default)]
struct MessageMotion {
    /// 是否已用一帧完整列表建立基线（切会话 / 首屏 / 跳转后重新建立）。
    initialized: bool,
    /// 基线最后一行的消息 id：只有更大的新 id 才算「新消息」并触发出场，
    /// 向上补历史页不会被误当成新消息。
    last_message_id: i64,
    visible: Vec<LineSnapshot>,
    entering: Vec<Entering>,
    ghosts: Vec<Ghost>,
}

impl MessageMotion {
    fn clear(&mut self) {
        *self = Self::default();
    }

    fn prune(&mut self, now: f64, live: impl Fn(RowKey) -> bool) {
        self.entering
            .retain(|entry| live(entry.key) && entry.anim.progress(now) < 1.0);
        self.ghosts
            .retain(|ghost| now - ghost.start < motion::DUST_MAX_AGE_SECS as f64);
    }

    fn push_shift(&self, now: f64) -> f32 {
        self.entering
            .iter()
            .map(|entry| entry.anim.height * (1.0 - entry.anim.progress(now)))
            .sum()
    }

    fn entering_for(&self, key: RowKey) -> Option<&EnterAnim> {
        self.entering
            .iter()
            .find(|entry| entry.key == key)
            .map(|entry| &entry.anim)
    }
}

#[derive(Clone, Copy)]
struct CachedHeight {
    sig: u64,
    height: f32,
}

/// 一个待绘制的行单元：单条消息，或同一 album_id 的连续媒体。
#[derive(Clone, Copy)]
struct Unit {
    start: usize,
    end: usize,
    album: bool,
    key: i64,
    /// 首个消息 id：跨帧比较「最后一条 / 新追加」用，不依赖已被替换的 messages 下标。
    first_id: i64,
    sig: u64,
    /// 行首的未读分隔（画在气泡之前，高度计入本行）。
    unread: bool,
    /// 本行参与排版的高度（缓存高度；视口上方的预绘行可能还是上一帧的槽位值）。
    ///
    /// `height` 是测量后的最新缓存，`laid_out` 是上一帧实际用来排版的高度。
    /// 两者之差要在下一帧布局前补进滚动偏移（见 [`RowWindow::prepare`]）。
    laid_out: f32,
    height: f32,
}

/// 当前视口顶部落在哪一行上（滚动锚定用， 的 KeepItemsInView）。
#[derive(Clone, Copy)]
struct Anchor {
    album: bool,
    id: i64,
    /// 视口顶部在这一行内部的偏移（0 = 行顶正好贴着视口顶部）。
    offset_in_row: f32,
    /// 上一帧这一行的内容 y：行高从估计校正成实际后，靠它算回补量。
    row_top: f32,
    /// 真实消息 id（相册行使用首个单元对应的消息 id）。
    message_id: i64,
}

/// 消息列表虚拟化状态：每个会话一份行高缓存。
#[derive(Default)]
pub struct RowWindow {
    chat: Option<i64>,
    width: f32,
    heights: HashMap<RowKey, CachedHeight>,
    /// 复用的行单元缓冲，避免每帧分配。
    units: Vec<Unit>,
    /// 已量到行高的指数滑动平均（估计未知行的兜底）。
    estimate: f32,
    /// 滚动锚：内容在上方变化时把这一行按原像素位置钉住，避免上翻补页时列表跳动。
    anchor: Option<Anchor>,
    /// 上一帧记录 `anchor` 时是否正跟随末尾：是的话这个锚点只是「贴底时蹭到的那一行」，
    /// 不代表真实滚动位置，离开贴底模式的第一帧不能据此纠偏，否则会和用户的上滚手势打架，
    /// 产生闪烁（先往回跳一下再定下来）。
    anchor_stuck: bool,
    last_drawn: usize,
    last_total: f32,
    /// 本帧已绘制消息的实际矩形，供定位与本地锚点使用。
    message_rects: Vec<(i64, Rect)>,
    /// 译文展示模式（0 弹窗 / 1 气泡内附加 / 2 原位替换）。
    ///
    /// 只有**模式**变化才需要整表重测：单条译文到达只影响它自己那一行。
    translation_mode: usize,
    /// 列表形状指纹：没变时直接复用上一帧的行单元（见 [`shape_fingerprint`]）。
    units_key: Option<u64>,
    units_built: u32,
    /// 本帧已经调用过 [`RowWindow::prepare`]：`show()` 不再重建行结构，也不再做
    /// 「下一帧才生效」的滚动补偿（补偿已经在布局前由调用方的 `vertical_scroll_offset` 生效）。
    prepared: bool,
    /// 上一帧内容顶部留白（`top_inset`）的取值：留白是滚动偏移的一部分，它的变化量
    /// 要并进 [`RowWindow::prepare`] 返回的 `shift`，否则「本帧量、下一帧才用」的
    /// 留白会让整段消息在换置顶卡 / 首次量出时跳一次。
    top_inset: f32,
    /// 上一帧每一行的实际排版位置（内容坐标顶部）与占用高度，用于结构变化 / 滚轮
    /// 跨帧后找回「上一帧真实视口顶部」。
    previous_layout: Vec<(RowKey, f32, f32)>,
    /// 上一帧开始布局前的滚动偏移（滚轮增量已在上一帧 `ScrollArea::end` 写回）。
    last_offset: Option<f32>,
    /// 本帧是否在连续滚动：是的话视口内的行先冻结上一帧高度，避免新测出的高度
    /// 让可见内容在本帧重排。
    scrolling: bool,
    /// 跳转目标还不在消息窗口里、退回全量绘制的连续帧数（给 `full` 兜底限帧）。
    full_frames: u8,
    /// 仅 UI 的出现 / 删除动效状态；业务数据仍只在 App 的 messages 里。
    motion: MessageMotion,
    /// 本帧 `prepare(..., animate=true)` 允许播放动效。旧路径 / 测试保持静默。
    motion_enabled: bool,
}

impl RowWindow {
    /// 丢弃缓存（切换会话 / 重置对话详情时调用；`chat` 不匹配时也会自动丢弃）。
    pub fn clear(&mut self) {
        self.chat = None;
        self.width = 0.0;
        self.heights.clear();
        self.units.clear();
        self.estimate = 0.0;
        self.anchor = None;
        self.anchor_stuck = false;
        self.last_drawn = 0;
        self.last_total = 0.0;
        self.message_rects.clear();
        self.units_key = None;
        self.units_built = 0;
        self.prepared = false;
        self.top_inset = 0.0;
        self.previous_layout.clear();
        self.last_offset = None;
        self.scrolling = false;
        self.full_frames = 0;
        self.motion.clear();
        self.motion_enabled = false;
    }

    /// 布局前准备：算好本帧的行结构 / 行高，并返回「为了让上一帧视口顶部那一行留在
    /// 原位，本帧滚动偏移要增加多少」。
    ///
    /// 调用契约：
    /// - 必须在构造 `ScrollArea` **之前**调用，并把它返回的 `shift` 叠到本帧偏移上：
    ///   `ScrollArea::vertical_scroll_offset((上一帧 offset + shift).max(0.0))`。
    ///   egui 在 `ScrollArea::begin` 里就把 offset 写进 state，本帧布局直接按新偏移
    ///   进行；用 `Ui::scroll_with_delta*` 则要等这一帧内容布局完才 `offset += delta`，
    ///   上翻补页会先整段错位一帧、下一帧再跳回来（用户看到的就是「整段列表跳动」）。
    /// - 返回值的符号与内容坐标同向：`shift > 0` = 锚点行上方多出了内容（上翻补页），
    ///   视口要多往下滚 `shift`；`shift < 0` = 上方内容变短了。`|shift| <= 0.5` 归零。
    /// - `focused` = 本帧不做锚点补偿（正在跳转定位，或正跟随末尾 stick_to_bottom）：
    ///   这两种情况的滚动位置由 egui 的 `scroll_to_rect` / `stick_to_end` 决定。
    /// - `top_inset` = 本帧「内容前缀」的高度：顶部浮层留白（页头 + 顶部话题栏 +
    ///   置顶卡）+ 历史 sentinel（见 message_view 的 `prefix_inset`）。它属于内容
    ///   坐标的一部分：前缀变化会让整段内容位移，变化量同样并进 `shift`（上一帧的
    ///   取值由 `RowWindow` 自己记，调用方只传本帧的值）。
    /// - `previous_offset` = 上一帧结束时的滚动偏移（滚轮已写回）。用它找回上一帧
    ///   真实视口顶部，避免拿滚轮前的旧锚点做补偿；直接调用方传 `None` 时退回
    ///   旧锚点差值。本帧的锚点由 `show()` 末尾按实际排版结果重新记录。
    ///
    /// 没有先调 `prepare()` 的直接调用方（会话线程视图 / 既有测试）由 `show()` 内部
    /// 走旧路径，不需要也不应该再调一次。
    pub fn prepare(
        &mut self,
        ctx: &egui::Context,
        chat_id: i64,
        messages: &[MessageView],
        opts: RowOpts,
        unread: Option<UnreadMarker>,
        focused: bool,
        top_inset: f32,
        previous_offset: Option<f32>,
        animate: bool,
    ) -> f32 {
        let previous_top_inset = self.top_inset;
        self.scrolling = !focused
            && previous_offset.is_some_and(|offset| {
                self.last_offset
                    .is_some_and(|last| (offset - last).abs() > 0.5)
            });
        self.last_offset = previous_offset;
        // 内容顶部留白变化量与行位差同向并进 shift：留白变大 = 内容起点下移，视口
        // 要跟着多滚同样的量，否则「本帧量、下一帧才用」的留白会让整段消息跳一次。
        let inset_shift = top_inset - previous_top_inset;
        self.top_inset = top_inset;
        // 地图缩略图请求要带会话 id（TDLib `getMapThumbnailFile` 的 chat_id，
        // 与位置消息一致）；内容部件拿不到会话上下文，
        // 和头像圆角一样走 egui 临时数据。
        crate::ui::pages::message::map_view::set_current_chat_id(ctx, chat_id);
        self.prepared = true;
        self.motion_enabled = animate;
        if !self.rebuild(ctx, chat_id, messages, opts, unread) {
            return 0.0;
        }
        // 布局前锚点补偿：上一帧记的「视口顶部那一行」在本帧行单元里找回来，它现在的
        // 内容 y 与上一帧的差值就是视口要补的滚动量（`scroll_with_delta` 只能下一帧
        let mut shift = 0.0f32;
        if !focused && !self.anchor_stuck {
            if let Some(offset) = previous_offset {
                // 滚轮的增量要到上一帧 `ScrollArea::end` 才写回 offset，上一帧记录的
                // 锚点行是滚轮前的视口顶部，已经对不上本帧位置。这里改用「上一帧
                // 结束时的真实偏移 + 上一帧实际排版高度」找回当时的视口顶部，
                // 再把「这一行在当前布局里的新位置」与旧位置相减：结构变化（补页 /
                // 删除）和测量高度变化都能在同一次布局前补偿掉。
                let visible_top = offset - previous_top_inset;
                let spacing = ctx.style_of(ctx.theme()).spacing.item_spacing.y;
                shift = self.shift_from_previous_layout(visible_top, spacing) + inset_shift;
                if shift.abs() <= 0.5 {
                    shift = 0.0;
                }
            } else if let Some(anchor) = self.anchor {
                // 没有上一帧偏移的直接调用方（测试 / 旧路径）：沿用锚点差值。
                let spacing = ctx.style_of(ctx.theme()).spacing.item_spacing.y;
                if let Some(row_top) = self.anchor_row_top(anchor, spacing) {
                    shift = row_top - anchor.row_top + inset_shift;
                    if shift.abs() <= 0.5 {
                        shift = 0.0;
                    }
                    if let Some(current) = self.anchor.as_mut() {
                        current.row_top = row_top;
                    }
                }
            }
        }
        shift
    }

    /// 上一帧视口顶部那一行，在当前布局里移动了多少。
    ///
    /// `visible_top` 是上一帧布局坐标系里的视口顶部（已扣掉内容前缀留白）。
    /// 旧行被裁掉时顺延到下一行仍在当前列表里的行；完全没有交集就不补偿。
    fn shift_from_previous_layout(&self, visible_top: f32, spacing: f32) -> f32 {
        let old = self
            .previous_layout
            .iter()
            .position(|(_, top, laid_out)| top + laid_out + spacing > visible_top + 0.5);
        let Some(start) = old else {
            return 0.0;
        };
        for (key, old_top, _) in &self.previous_layout[start..] {
            let Some(index) = self
                .units
                .iter()
                .position(|unit| unit.album == key.album && unit.key == key.id)
            else {
                continue;
            };
            let new_top: f32 = self.units[..index]
                .iter()
                .map(|unit| unit.height + spacing)
                .sum();
            return new_top - old_top;
        }
        0.0
    }

    /// 锚点行在「当前行单元」里的内容 y。锚点行不在本帧列表里（被裁掉 / 换会话）
    /// 时返回 `None`：不补偿，等 `show()` 末尾重新记录锚点。
    fn anchor_row_top(&self, anchor: Anchor, spacing: f32) -> Option<f32> {
        let index = self
            .units
            .iter()
            .position(|unit| unit.album == anchor.album && unit.key == anchor.id)?;
        Some(
            self.units[..index]
                .iter()
                .map(|unit| unit.laid_out + spacing)
                .sum(),
        )
    }

    /// 重建行单元与行高缓存（译文签名 → 切会话重置 → 空表 → 形状指纹 → 填行高）。
    ///
    /// 返回 `false` 表示消息列表为空：调用方不必再布局，也谈不上锚点补偿。
    fn rebuild(
        &mut self,
        ctx: &egui::Context,
        chat_id: i64,
        messages: &[MessageView],
        opts: RowOpts,
        unread: Option<UnreadMarker>,
    ) -> bool {
        // 只有译文**模式**变化（弹窗 / 附加 / 原位替换）会改变所有译文行的排版，才整表重测。
        //
        // 估计高度重排一次 —— 用户看到的就是「消息页面闪跳」。单条译文只影响它自己
        // 那一行，而画到的行每帧都重新量高并写回缓存，自己会校正。
        let translation_mode = crate::ui::pages::message::translation::mode(ctx);
        if self.translation_mode != translation_mode {
            self.translation_mode = translation_mode;
            self.heights.clear();
            // 行高整表作废：行单元缓存也得跟着作废，否则 unit.height 还是旧值。
            self.units_key = None;
        }
        self.message_rects.clear();
        if self.chat != Some(chat_id) {
            self.chat = Some(chat_id);
            self.width = 0.0;
            self.heights.clear();
            self.estimate = 0.0;
            self.anchor = None;
            self.anchor_stuck = false;
            self.last_drawn = 0;
            self.last_total = 0.0;
            self.units_key = None;
            self.top_inset = 0.0;
            self.previous_layout.clear();
            self.last_offset = None;
            self.scrolling = false;
            self.full_frames = 0;
            self.motion.clear();
        }
        if messages.is_empty() {
            // 列表清空：行单元缓存不能留着（下次消息窗口长度可能恰好相同）。
            self.units_key = None;
            self.units.clear();
            self.previous_layout.clear();
            self.motion.clear();
            return false;
        }

        // 行单元只在「列表形状」变了时重建：`build_units` 要给每条消息算正文签名
        // 与摘要状态（`summary::content_signature`），外加一次 `Vec` 分配，全是
        // O(消息数) 的活；滚动 / 停留时这些结果一个字都不会变。每帧只跑 O(1) 的
        // `shape_fingerprint`（不再逐条全量哈希所有字段）。
        //
        // 摘要状态仍进「逐行签名」：摘要展开 / 收起只让被改写的那一行重新测量，
        // 不整表作废（整表作废会把上方量过的行退回估计高度，切摘要时整段消息跳）。
        // 摘要状态不落在 `MessageView` 上（App 每帧写进 egui 临时数据），
        // 必须显式并进指纹：摘要展开 / 结果异步回来时行高要重测。
        let summary_generation = crate::ui::pages::message::summary::fingerprint(ctx);
        let units_key = shape_fingerprint(messages, opts, unread, summary_generation);
        let rebuild_units = self.units_key != Some(units_key);
        let mut previous_units = Vec::new();
        if rebuild_units {
            self.units_key = Some(units_key);
            self.units_built = self.units_built.saturating_add(1);
            // 结构变化时保留仍存在的行「上一帧实际排版高度」：补页 / 追加消息
            // 不应该把视口里还没结算的测量差值直接抹平。
            previous_units = std::mem::take(&mut self.units);
            let summary_sigs: Vec<u64> = messages
                .iter()
                .map(|message| {
                    crate::ui::pages::message::summary::content_signature(ctx, message.id)
                })
                .collect();
            self.build_units(messages, opts, unread, &summary_sigs);
        }

        // 每行高度：缓存命中就用上次实际值，否则用估计值。高度之和就是内容总高。
        //
        // 只有重建过行单元才需要重新查高度缓存：行单元没变时 `unit.height` 就是
        // 上一帧的实际 / 估计值，直接累加（省掉每帧 n 次 HashMap 查找）。
        if rebuild_units {
            let estimate = self.estimate;
            for index in 0..self.units.len() {
                let unit = self.units[index];
                let key = RowKey {
                    album: unit.album,
                    id: unit.key,
                };
                let height = match self.heights.get(&key) {
                    Some(cached) if cached.sig == unit.sig => cached.height,
                    _ => {
                        let kind_estimate = estimate_height(&messages[unit.start], unit.album);
                        let height = if estimate > 0.0 {
                            // 同一会话的真实行高比类型猜测可靠：文本行尤其明显。
                            (kind_estimate + estimate * 2.0) / 3.0
                        } else {
                            kind_estimate
                        };
                        // 估计值也要落缓存：否则未画到的行会随 estimate 每帧漂移，
                        // 内容总高一直变，锚定校正被每帧触发，滚动时就会来回抽。
                        self.heights.insert(
                            key,
                            CachedHeight {
                                sig: unit.sig,
                                height,
                            },
                        );
                        height
                    }
                };
                self.units[index].height = height;
                self.units[index].laid_out = height;
            }
            if !previous_units.is_empty() {
                let old: HashMap<RowKey, (u64, f32)> = previous_units
                    .iter()
                    .map(|unit| {
                        (
                            RowKey {
                                album: unit.album,
                                id: unit.key,
                            },
                            (unit.sig, unit.laid_out),
                        )
                    })
                    .collect();
                for unit in &mut self.units {
                    let key = RowKey {
                        album: unit.album,
                        id: unit.key,
                    };
                    if let Some((sig, laid_out)) = old.get(&key) {
                        if *sig == unit.sig {
                            unit.laid_out = *laid_out;
                        }
                    }
                }
            }
            self.reconcile_motion(ctx.input(|input| input.time), &previous_units, messages);
        }
        let now = ctx.input(|input| input.time);
        let live_keys: HashSet<RowKey> = self
            .units
            .iter()
            .map(|unit| RowKey {
                album: unit.album,
                id: unit.key,
            })
            .collect();
        self.motion.prune(now, |key| live_keys.contains(&key));
        true
    }

    /// 列表结构变化时，把上一帧的可见行快照换算成进入动画 / 删除尘埃。
    ///
    /// 只在确实重建行单元时调用。切会话、跳转、首屏揭示等帧 `motion_enabled=false`
    /// 会清掉全部中间状态并重建基线，不把换窗当删除。
    fn reconcile_motion(&mut self, now: f64, previous_units: &[Unit], messages: &[MessageView]) {
        let old_keys: HashSet<RowKey> = previous_units
            .iter()
            .map(|unit| RowKey {
                album: unit.album,
                id: unit.key,
            })
            .collect();
        let live_keys: HashSet<RowKey> = self
            .units
            .iter()
            .map(|unit| RowKey {
                album: unit.album,
                id: unit.key,
            })
            .collect();
        let new_last_id = self.units.last().and_then(|unit| {
            messages
                .get(unit.end.saturating_sub(1))
                .map(|message| message.id)
        });
        if !self.motion_enabled {
            self.motion.clear();
            self.motion.initialized = true;
            self.motion.last_message_id = new_last_id.unwrap_or_default();
            return;
        }
        if !self.motion.initialized {
            self.motion.initialized = true;
            self.motion.last_message_id = new_last_id.unwrap_or_default();
            return;
        }

        // 待发临时消息被服务端消息替换：新旧 id 不同、位置相同、内容相同。
        // 这是同一条消息的「落定」，不是删除 + 新增，不能吹散也不能再入场一次。
        let mut renames: Vec<(RowKey, RowKey)> = Vec::new();
        let mut renamed_targets: HashSet<RowKey> = HashSet::new();
        for line in &self.motion.visible {
            if live_keys.contains(&line.key) {
                continue;
            }
            let Some(old_index) = previous_units.iter().position(|unit| {
                RowKey {
                    album: unit.album,
                    id: unit.key,
                } == line.key
            }) else {
                continue;
            };
            let Some(new_unit) = self.units.get(old_index) else {
                continue;
            };
            let new_key = RowKey {
                album: new_unit.album,
                id: new_unit.key,
            };
            if new_key == line.key || old_keys.contains(&new_key) {
                continue;
            }
            let (Some(old_first), Some(new_first)) =
                (line.messages.first(), messages.get(new_unit.start))
            else {
                continue;
            };
            if outgoing_send_settled(old_first, new_first) {
                renames.push((line.key, new_key));
                renamed_targets.insert(new_key);
            }
        }
        for (old_key, new_key) in &renames {
            if let Some(entry) = self
                .motion
                .entering
                .iter_mut()
                .find(|entry| entry.key == *old_key)
            {
                entry.key = *new_key;
            }
        }

        // 上一帧确实画过、现在从列表里消失的行 → 尘埃幽灵。
        let mut spawned: Vec<Ghost> = Vec::new();
        self.motion.visible.retain(|line| {
            if live_keys.contains(&line.key) {
                return true;
            }
            if renames.iter().any(|(old_key, _)| *old_key == line.key) {
                return false;
            }
            let eligible = line
                .messages
                .first()
                .is_some_and(|message| !matches!(message.shape(), Shape::Centered));
            let duplicate = self
                .motion
                .ghosts
                .iter()
                .any(|ghost| ghost.line.key == line.key);
            if eligible && !duplicate {
                let seed = (line.key.id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
                    ^ now.to_bits().rotate_left(21)
                    ^ u64::from(line.key.album);
                spawned.push(Ghost {
                    // H11：幽灵要跨帧独立持有快照；`retain` 闭包只借到行引用，不能移出。
                    line: line.clone(),
                    start: now,
                    seed,
                });
            }
            false
        });
        self.motion.ghosts.extend(spawned);

        // 只在列表尾部追加的、id 更大的单元才算新消息。向上补页 / 换窗的 id 更小，
        // 不进这里；首帧基线已在上面的 initialized 分支处理。
        let baseline = self.motion.last_message_id;
        if baseline > 0 {
            for unit in &self.units {
                let key = RowKey {
                    album: unit.album,
                    id: unit.key,
                };
                if old_keys.contains(&key)
                    || renamed_targets.contains(&key)
                    || self.motion.entering.iter().any(|entry| entry.key == key)
                {
                    continue;
                }
                if unit.first_id > baseline {
                    let kind = motion::enter_kind_for(&messages[unit.start..unit.end]);
                    self.motion.entering.push(Entering {
                        key,
                        anim: EnterAnim::new(kind, now, unit.height.max(1.0)),
                    });
                }
            }
        }
        self.motion.last_message_id = new_last_id.unwrap_or(baseline);
    }

    /// 内容宽度变化：只调整「没量过的行」的估计高度，不整表作废。
    ///
    /// 整表作废会让上方留白立刻换成按内容类型猜的高度，视口在这一帧整体位移几百像素，
    /// 连续拖动时每越过容差还再抖一次——这就是「拖分界线消息剧烈跳动」。现在画出来的
    /// 行逐行重测并写回缓存，视口靠滚动锚定保持不动。
    fn sync_width(&mut self, width: f32) {
        let delta = (self.width - width).abs();
        if delta > WIDTH_TOLERANCE {
            // 大幅改变（窗口缩放）：没量过的行按宽度比例修正估计，文字越窄越高，
            // 内容总高与滚动条比例不至于失真；已量过的行高保留，所以视口不会跳。
            let ratio = (self.width.max(1.0) / width.max(1.0)).clamp(0.5, 2.0);
            if self.estimate > 0.0 {
                self.estimate = (self.estimate * ratio).clamp(0.0, 4000.0);
            }
        }
        self.width = width;
    }

    /// 旧路径的锚点补偿：给没有先调 [`RowWindow::prepare`] 的直接调用方保留。
    ///
    /// `ui.scroll_with_delta_animation` 的增量在内容布局之后才写回 ScrollArea 的
    /// offset（下一帧生效），所以这里补的是「这一帧已经错掉的位移」：用户会先看到
    /// 一帧错位。消息区已经改用 `prepare()` + `vertical_scroll_offset`。
    fn compensate_after_layout(&mut self, ui: &mut Ui, skip: bool) {
        if skip || self.anchor_stuck {
            return;
        }
        let Some(anchor) = self.anchor else {
            return;
        };
        let Some(row_top) = self.anchor_row_top(anchor, ui.spacing().item_spacing.y) else {
            return;
        };
        let shift = row_top - anchor.row_top;
        if shift.abs() <= 0.5 {
            return;
        }
        // 补偿是「把已经发生的位移抵消掉」，必须立即生效，不能走滚动动画，
        // 否则拖动分界线时会连续追帧，同样看着在抖。
        ui.scroll_with_delta_animation(
            egui::vec2(0.0, -shift),
            egui::style::ScrollAnimation::none(),
        );
    }

    /// 绘制消息列表，只画视口附近的行。
    ///
    /// 调用方先调 [`RowWindow::prepare`] 拿到 `shift` 并用 `vertical_scroll_offset`
    /// 覆盖本帧偏移时，本帧布局已经完全对齐：`show()` 只负责宽度、可视窗口、绘制与
    /// 锚点记录。没有先 `prepare()` 的直接调用方走旧路径（本地重建行结构 + 下一帧才
    /// 生效的 `scroll_with_delta_animation` 补偿）。
    ///
    /// 参数与 `super::rows_with_context_unread` 一一对应，另外多一个 `chat_id`（行高
    /// 缓存分桶）与 `focus`（正在等待定位的目标消息 id）。
    pub fn show(
        &mut self,
        ui: &mut Ui,
        chat_id: i64,
        messages: &[MessageView],
        opts: RowOpts,
        unread: Option<UnreadMarker>,
        focus: Option<i64>,
        // 本帧滚动位置是否由 egui 决定（跟随末尾 / 一键到底 / 首屏定位 / 跳转等待）：
        // 这些帧里「视口顶部蹭到的行」不代表真实滚动位置，锚定校正要跳过，下一帧也
        // 先不补（见 `anchor_stuck`），否则离开这些模式的第一帧会被一个假锚点拉一下
        // 否则消息加载完的瞬间整段列表会跳一段距离。
        stick_to_bottom: bool,
        mut on_context: Option<&mut dyn FnMut(i64, Rect, Pos2)>,
    ) {
        let prepared = std::mem::take(&mut self.prepared);
        let now = ui.input(|input| input.time);
        set_avatar_radius(ui, opts.avatar_radius);
        super::set_bubble_style(ui, opts.bubble_radius, opts.bubble_symmetrical);
        super::set_metrics(ui, opts.metrics);
        // 地图缩略图请求要带会话 id（TDLib `getMapThumbnailFile` 的 chat_id，
        // 与位置消息一致）；内容部件拿不到会话上下文，
        // 和头像圆角一样走 egui 临时数据。
        crate::ui::pages::message::map_view::set_current_chat_id(ui.ctx(), chat_id);
        if !prepared {
            // 旧路径没有 `prepare()` 的动效开关：保持原有逐帧稳定，不播动画。
            self.motion.clear();
            self.motion_enabled = false;
            // 旧路径：直接调用方（会话线程视图 / 既有测试）没有先调 `prepare()`。
            // 行结构与行高在这里本地重建，锚点补偿走 `scroll_with_delta_animation`
            // （egui 在内容布局之后才应用，下一帧生效）。
            if !self.rebuild(ui.ctx(), chat_id, messages, opts, unread) {
                return;
            }
            self.compensate_after_layout(ui, stick_to_bottom || focus.is_some());
        } else if messages.is_empty() {
            // `prepare()` 已经把行单元清空了，本帧不必再布局。
            return;
        }
        // 内容宽度变化（窗口缩放 / 拖动会话列表与消息区之间的分界线）：两条路径共用。
        self.sync_width(ui.available_width().max(1.0));

        // 行高已经在 `rebuild()` 里填好（缓存命中用实际值，否则用估计值）；
        // 所有行单元高度之和就是内容总高。
        let total: f32 = self.units.iter().map(|unit| unit.laid_out).sum();
        let motion_enabled = self.motion_enabled;
        let mut old_visible = if motion_enabled {
            std::mem::take(&mut self.motion.visible)
        } else {
            Vec::new()
        };
        let mut new_visible: Vec<LineSnapshot> = Vec::new();
        // 新消息入场时整段可见行向下借位再归零（Unigram ChatView 的 Offset.Y: diff -> 0）。
        let push_shift = if motion_enabled {
            self.motion.push_shift(now)
        } else {
            0.0
        };

        // 视口在「内容坐标」里的范围：ui.cursor() 是屏幕坐标，减去内容起点即可。
        let content_top = ui.cursor().min.y;
        let clip = ui.clip_rect();
        let visible_top = clip.min.y - content_top;
        let visible_bottom = clip.max.y - content_top;

        let spacing_y = ui.spacing().item_spacing.y;
        // 视口附近的绘制窗口。这里必须和实际排版使用同一坐标系：每行占的是
        // `laid_out + item_spacing`。只用行高求前缀会在长列表里少算
        // `spacing × 行数`，窗口整体偏到视口下方，顶部一整段消息被当成「不用画」，
        // 真机表现就是上滚时消息跳过 / 顶部露白。
        let mut offset = 0.0f32;
        let mut first = 0usize;
        while first + 1 < self.units.len()
            && offset + self.units[first].laid_out + spacing_y < visible_top - BUFFER
        {
            offset += self.units[first].laid_out + spacing_y;
            first += 1;
        }
        let mut last = first;
        let mut cursor = offset;
        while last < self.units.len() && cursor <= visible_bottom + BUFFER {
            cursor += self.units[last].laid_out + spacing_y;
            last += 1;
        }
        // 跳转定位 / 首次打开定位期间，目标行必须真的被画到，调用方 scroll_to_rect 才能
        // 连续几帧锁定它：只额外画目标行上下各一屏 + 缓冲，其余行仍按缓存高度占位
        // （留白与绘制用同一份高度，目标矩形不变）。
        let span = (clip.height() + BUFFER).max(BUFFER);
        let focus_range = focus.and_then(|id| {
            let index = self.units.iter().position(|unit| {
                messages[unit.start..unit.end]
                    .iter()
                    .any(|message| message.id == id)
            })?;
            let mut start = index;
            let mut above = 0.0f32;
            while start > 0 && above < span {
                start -= 1;
                above += self.units[start].laid_out + spacing_y;
            }
            let mut end = index + 1;
            let mut below = 0.0f32;
            while end < self.units.len() && below < span {
                below += self.units[end].laid_out + spacing_y;
                end += 1;
            }
            Some((start, end))
        });
        // 目标还不在当前列表里（等补页）时退回全量绘制；但要限帧：每帧 O(n) 行布局，
        // 补页慢时会把整段历史反复重排（进会话就掉帧）。超限后按普通虚拟化绘制，
        // 目标一直画不出来时 App 侧还有跳转等待超时兜底。
        let target_missing = focus.is_some() && focus_range.is_none();
        if target_missing {
            self.full_frames = self.full_frames.saturating_add(1);
        } else {
            self.full_frames = 0;
        }
        let full = target_missing && self.full_frames <= FULL_FRAME_LIMIT;
        let should_draw = |index: usize| {
            full || (first..last).contains(&index)
                || focus_range.is_some_and(|(start, end)| (start..end).contains(&index))
        };

        let mut measured_sum = 0.0f32;
        let mut corrected_total = total;
        let mut measured_count = 0u32;
        // 本帧实际排版用了多少高度（视口上方的行用上一帧槽位，不用本帧实测值）：
        // 锚点行位必须按它记录，下一帧 `prepare()` 才能把「本帧新测出的高度差」
        // 变成布局前的偏移补偿。直接记录实测值会让这部分差值永久丢失，表现为
        // 上滚时每批新行进入缓冲区都把可见消息顶走一段。
        let mut layout_top = 0.0f32;
        let mut anchor = None;
        let hold_visible = prepared && self.scrolling;
        self.previous_layout.clear();
        // 跳过的行：按缓存高度直接占位，不做布局（连续跳过的行合并成一次 add_space）。
        let mut skipped = 0.0f32;
        let mut skipped_count = 0usize;
        for index in 0..self.units.len() {
            if !should_draw(index) {
                let slot = self.units[index].height;
                self.units[index].laid_out = slot;
                self.previous_layout.push((
                    RowKey {
                        album: self.units[index].album,
                        id: self.units[index].key,
                    },
                    layout_top,
                    slot,
                ));
                skipped += slot;
                skipped_count += 1;
                if anchor.is_none() && layout_top + slot + spacing_y > visible_top + 0.5 {
                    let unit = self.units[index];
                    anchor = Some(Anchor {
                        album: unit.album,
                        id: unit.key,
                        message_id: messages[unit.start].id,
                        offset_in_row: visible_top - layout_top,
                        row_top: layout_top,
                    });
                }
                layout_top += slot + spacing_y;
                continue;
            }
            if skipped_count > 0 {
                // 合并占位必须补回每行之间的间距：直接 `add_space(sum(height))`
                // 只会产生一次间距，绘制窗口每跨过一行就少 spacing，累积起来
                // 就是上滚时几十像素的漂移。
                ui.add_space(skipped + spacing_y * (skipped_count - 1) as f32);
                skipped = 0.0;
                skipped_count = 0;
            }
            let unit = self.units[index];
            let slot_height = unit.laid_out;
            let before = ui.cursor().min.y;
            let rect_left = ui.max_rect().left();
            let rect_right = ui.max_rect().right();
            let key = RowKey {
                album: unit.album,
                id: unit.key,
            };
            let enter = motion_enabled
                .then(|| self.motion.entering_for(key).copied())
                .flatten();
            let enter_alpha = enter.map(|anim| anim.alpha(now)).unwrap_or(1.0);
            let enter_x = enter.map(|anim| anim.horizontal_shift(now)).unwrap_or(0.0);
            let draw_left = rect_left + enter_x;
            let draw_top = before + push_shift;
            // 视口内的行按上一帧槽位高度参与本帧排版：实测值先写缓存，等它离开
            // 视口（滚出上/下边界）再采用；视口上方的行由 `prepare()` 在布局前
            // 把高度差补进滚动偏移，所以可以直接用最新值。否则本帧测出「比估计
            // 高/矮」会立刻把后面的行推走一截，看起来就是上滚时消息抖动、跳行。
            let above_viewport = layout_top + slot_height + spacing_y <= visible_top + 0.5;
            let below_viewport = layout_top >= visible_bottom - 0.5;
            let pending_measure = (unit.height - slot_height).abs() > 0.5;
            let slot_rect = Rect::from_min_size(
                pos2(draw_left, draw_top),
                egui::vec2((rect_right - rect_left).max(1.0), slot_height.max(1.0)),
            );
            // 行在独立子 Ui 里排版：父 Ui 的光标由本函数按 `slot_height` 推进，
            // 不受行内真实内容高度影响。子 Ui 的 id 按行单元固定，跨帧稳定。
            let mut row_ui = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("message-row", unit.album, unit.key))
                    .max_rect(Rect::from_min_size(
                        pos2(draw_left, draw_top),
                        egui::vec2((rect_right - rect_left).max(1.0), ROW_MEASURE_MAX_HEIGHT),
                    ))
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            if pending_measure && !above_viewport && !below_viewport {
                // 视口内的未定高行先裁到槽位：实测高度下一帧才采用，避免本帧
                // 内容溢出压到下面的行。
                row_ui.set_clip_rect(ui.clip_rect().intersect(slot_rect));
            }
            if enter_alpha < 0.999 {
                row_ui.set_opacity(enter_alpha);
            }
            if unit.unread {
                if let Some(marker) = unread {
                    jump::unread_separator(&mut row_ui, marker.count);
                }
            }
            // 日期分隔 / 分组间距都在 row / album_row 内部完成，和全量绘制一致。
            let prev = unit
                .start
                .checked_sub(1)
                .and_then(|index| messages.get(index));
            let next = messages.get(unit.end);
            let break_after = unread
                .map(|marker| next.map(|m| m.id) == Some(marker.before_message_id))
                .unwrap_or(false);
            if unit.album {
                let album: Vec<&MessageView> = messages[unit.start..unit.end].iter().collect();
                album_row(&mut row_ui, &album, prev, opts);
            } else {
                // 分组边界要下一行才判得出来：相册 / 单条都按原始消息序列取后继。
                row(
                    &mut row_ui,
                    &messages[unit.start],
                    Neighbors {
                        prev,
                        next,
                        break_before: unit.unread,
                        break_after,
                    },
                    opts,
                );
            }
            let bubble_abs = motion::take_bubble_rect(ui.ctx(), messages[unit.start].id);
            let height = (row_ui.min_rect().bottom() - draw_top).max(1.0);
            measured_sum += height;
            measured_count += 1;
            self.units[index].height = height;
            self.heights.insert(
                key,
                CachedHeight {
                    sig: unit.sig,
                    height,
                },
            );
            if let Some(anim) = motion_enabled
                .then(|| {
                    self.motion
                        .entering
                        .iter_mut()
                        .find(|entry| entry.key == key)
                })
                .flatten()
            {
                // 首帧只有估计高度；量到真实高度后下一帧的借位不再跳。
                anim.anim.height = height;
            }
            let layout_height = if above_viewport || below_viewport || !hold_visible {
                unit.height
            } else {
                slot_height
            };
            self.units[index].laid_out = layout_height;
            self.previous_layout.push((key, layout_top, layout_height));
            let rect = Rect::from_min_max(
                pos2(rect_left, before),
                pos2(rect_right, before + layout_height),
            );
            ui.advance_cursor_after_rect(rect);
            corrected_total += layout_height - slot_height;
            if anchor.is_none() && layout_top + layout_height + spacing_y > visible_top + 0.5 {
                anchor = Some(Anchor {
                    album: unit.album,
                    id: unit.key,
                    message_id: messages[unit.start].id,
                    offset_in_row: visible_top - layout_top,
                    row_top: layout_top,
                });
            }
            // 视觉 / 命中矩形：跟随入场动画的借位；布局与滚动仍按最终位置。
            let hit_rect = rect.translate(egui::vec2(enter_x, push_shift));
            if motion_enabled {
                let row_draw_rect = Rect::from_min_size(
                    pos2(draw_left, draw_top),
                    egui::vec2((rect_right - rect_left).max(1.0), height),
                );
                let bubble = bubble_abs
                    .map(|rect| rect.intersect(row_draw_rect))
                    .filter(|rect| rect.is_positive())
                    .map(|rect| {
                        Rect::from_min_max(
                            pos2(
                                rect.left() - row_draw_rect.left(),
                                rect.top() - row_draw_rect.top(),
                            ),
                            pos2(
                                rect.right() - row_draw_rect.left(),
                                rect.bottom() - row_draw_rect.top(),
                            ),
                        )
                    })
                    .unwrap_or_else(|| Rect::from_min_size(Pos2::ZERO, row_draw_rect.size()));
                let prev_copy = prev;
                let next_copy = next;
                let neighbor_stamp = neighbor_stamp(prev_copy, next_copy);
                let old_pos = old_visible.iter().position(|line| {
                    line.key == key && line.sig == unit.sig && line.neighbor_stamp == neighbor_stamp
                });
                let sig_pos = old_pos.or_else(|| {
                    old_visible
                        .iter()
                        .position(|line| line.key == key && line.sig == unit.sig)
                });
                let mut line = if let Some(pos) = sig_pos {
                    let mut existing = old_visible.swap_remove(pos);
                    if old_pos.is_none() {
                        existing.prev = prev_copy.cloned();
                        existing.next = next_copy.cloned();
                        existing.neighbor_stamp = neighbor_stamp;
                    }
                    existing
                } else {
                    LineSnapshot {
                        key,
                        sig: unit.sig,
                        local_top: layout_top,
                        height,
                        width: row_draw_rect.width(),
                        messages: messages[unit.start..unit.end].to_vec(),
                        prev: prev_copy.cloned(),
                        next: next_copy.cloned(),
                        neighbor_stamp,
                        break_before: unit.unread,
                        break_after,
                        bubble,
                        outgoing: messages[unit.start].outgoing,
                    }
                };
                line.local_top = layout_top;
                line.height = height;
                line.width = row_draw_rect.width();
                line.bubble = bubble;
                line.break_before = unit.unread;
                line.break_after = break_after;
                line.outgoing = messages[unit.start].outgoing;
                new_visible.push(line);
            }
            layout_top += layout_height + spacing_y;
            for message in &messages[unit.start..unit.end] {
                self.message_rects.push((message.id, hit_rect));
            }
            if let Some(callback) = on_context.as_deref_mut() {
                // 整行命中区用内容 Ui 的完整宽度：虚拟化只画视口附近的行，
                // 用 min_rect 会让命中宽度随滚动位置变化。
                let message_id = messages[unit.start].id;
                // 只用 hover sense：这个整行覆盖层注册在行内容之后，带 click sense 会变成
                let hit = ui.interact(
                    hit_rect,
                    ui.scope_id().with(("message-context", message_id)),
                    egui::Sense::hover(),
                );
                if let Some(pos) = context_pos(ui, hit_rect, &hit) {
                    if !text_selection::swallows_touch_context(ui.ctx(), message_id, pos) {
                        callback(message_id, hit_rect, pos);
                    }
                }
            }
        }

        // 末尾没画的行：同样按缓存高度占位，保证滚动范围稳定。
        if skipped_count > 0 {
            ui.add_space(skipped + spacing_y * (skipped_count - 1) as f32);
        }
        if motion_enabled {
            self.motion.visible = new_visible;
            old_visible.clear();
            self.paint_ghosts(ui, now, content_top, opts);
            let live_keys: HashSet<RowKey> = self
                .units
                .iter()
                .map(|unit| RowKey {
                    album: unit.album,
                    id: unit.key,
                })
                .collect();
            self.motion.prune(now, |key| live_keys.contains(&key));
            if !self.motion.entering.is_empty() || !self.motion.ghosts.is_empty() {
                ui.ctx()
                    .request_repaint_after(crate::pacing::frame_interval(ui.ctx()));
            }
        }

        if measured_count > 0 {
            let average = measured_sum / measured_count as f32;
            self.estimate = if self.estimate <= 0.0 {
                average
            } else {
                self.estimate * 0.85 + average * 0.15
            };
        }
        self.last_drawn = measured_count as usize;
        self.last_total = corrected_total;
        self.anchor = anchor;
        self.anchor_stuck = stick_to_bottom;
        // 转账详情是全局弹窗：虚拟化路径（主会话消息区）也要在行渲染之后画。
        ton_transfer::draw_dialog(ui.ctx());
    }

    /// 把刚删除行的幽灵按内容坐标覆画在列表上：先画原气泡（半透明淡出），
    /// 再用相同的确定性粒子散开。幽灵不参加布局，后续行已经正常合拢。
    fn paint_ghosts(&mut self, ui: &mut Ui, now: f64, content_top: f32, opts: RowOpts) {
        if self.motion.ghosts.is_empty() {
            return;
        }
        let clip = ui.clip_rect();
        let left = ui.max_rect().left();
        // H11：Context 句柄是 Arc 计数的共享所有权（egui 约定），拿来跨 ghost_ui 的
        // 可变借用取气泡矩形登记；不复制任何消息 / 列表数据。
        let ctx = ui.ctx().clone();
        for ghost in &self.motion.ghosts {
            let elapsed = (now - ghost.start).max(0.0) as f32;
            if elapsed >= motion::DUST_MAX_AGE_SECS
                || ghost.line.height <= 0.5
                || ghost.line.width <= 1.0
            {
                continue;
            }
            let rect = Rect::from_min_size(
                pos2(left, content_top + ghost.line.local_top),
                egui::vec2(ghost.line.width, ghost.line.height),
            );
            // 粒子会离开气泡最多约 180pt，裁剪前多留一段，别提前裁掉飞行中的灰。
            if !rect.expand(200.0).intersects(clip) {
                continue;
            }
            let alpha = motion::ghost_alpha(elapsed);
            if alpha > 0.005 {
                let mut ghost_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt((
                            "message-ghost-row",
                            ghost.line.key.album,
                            ghost.line.key.id,
                            ghost.start.to_bits(),
                        ))
                        .max_rect(Rect::from_min_size(
                            rect.min,
                            egui::vec2(rect.width(), ROW_MEASURE_MAX_HEIGHT),
                        ))
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                ghost_ui.set_clip_rect(clip.intersect(rect.expand(4.0)));
                // 幽灵只是画面残影：禁交互，避免动画期间点中不存在的消息按钮；
                // `disable()` 会乘一次 disabled_alpha，随后用 set_opacity 恢复实际残影透明度。
                ghost_ui.disable();
                ghost_ui.set_opacity(alpha);
                if ghost.line.key.album {
                    let album: Vec<&MessageView> = ghost.line.messages.iter().collect();
                    album_row(&mut ghost_ui, &album, ghost.line.prev.as_ref(), opts);
                } else if let Some(message) = ghost.line.messages.first() {
                    row(
                        &mut ghost_ui,
                        message,
                        Neighbors {
                            prev: ghost.line.prev.as_ref(),
                            next: ghost.line.next.as_ref(),
                            break_before: ghost.line.break_before,
                            break_after: ghost.line.break_after,
                        },
                        opts,
                    );
                }
                if let Some(first) = ghost.line.messages.first() {
                    let _ = motion::take_bubble_rect(&ctx, first.id);
                }
            }
            let Some(first) = ghost.line.messages.first() else {
                continue;
            };
            let bubble = Rect::from_min_size(
                rect.min + ghost.line.bubble.min.to_vec2(),
                ghost.line.bubble.size(),
            );
            let fill = super::bubble_fill(first);
            let ink = if ghost.line.outgoing {
                theme::with_self_bubble_text(|| theme::text_primary())
            } else {
                theme::text_primary()
            };
            let painter = ui.painter().with_clip_rect(clip);
            motion::paint_dust(
                &painter,
                clip,
                bubble,
                fill,
                ink,
                ghost.line.outgoing,
                ghost.seed,
                elapsed,
            );
        }
    }

    /// 返回当前视口顶部真实落入的消息 id 与行内偏移。
    pub fn visible_anchor(&self) -> Option<(i64, f32)> {
        self.anchor
            .map(|anchor| (anchor.message_id, anchor.offset_in_row))
    }

    /// 返回本帧已绘制消息的实际矩形。
    pub fn message_rect(&self, id: i64) -> Option<Rect> {
        self.message_rects
            .iter()
            .find(|(message_id, _)| *message_id == id)
            .map(|(_, rect)| *rect)
    }

    pub fn last_drawn(&self) -> usize {
        self.last_drawn
    }

    pub fn last_total_height(&self) -> f32 {
        self.last_total
    }

    /// 本帧真正落在 `viewport` 里的消息中最大的 id（已读上报用）。
    ///
    /// `message_rects` 里除了视口内的行，还有视口上下各 `BUFFER` 的预绘行、跳转
    /// 定位时上下各一屏的目标行、以及 `full_frames` 兜底时的整段历史：它们都被
    /// 「画」了，但用户根本没看到。已读只能按本函数算，`viewport` 由调用方按输入条
    /// 上沿裁好（见 message_view 的 `message_viewport`）。
    pub fn highest_visible_id(&self, viewport: Rect) -> Option<i64> {
        highest_visible_id_in(&self.message_rects, viewport)
    }

    pub fn units_built(&self) -> u32 {
        self.units_built
    }

    /// 把消息列表切成「行单元」：单条消息 / 连续同 album_id 的相册。
    fn build_units(
        &mut self,
        messages: &[MessageView],
        opts: RowOpts,
        unread: Option<UnreadMarker>,
        summary_sigs: &[u64],
    ) {
        let units = &mut self.units;
        units.clear();
        let mut index = 0usize;
        let mut prev: Option<&MessageView> = None;
        while index < messages.len() {
            let msg = &messages[index];
            let album_id = super::album_group_id(msg);
            let mut end = index + 1;
            if album_id != 0 {
                while end < messages.len() {
                    if super::album_group_id(&messages[end]) == album_id {
                        end += 1;
                    } else {
                        break;
                    }
                }
            }
            let last = &messages[end - 1];
            let day = prev.map(|prev| day_index(prev.date)) != Some(day_index(msg.date));
            let unread_before = unread.map(|marker| marker.before_message_id) == Some(msg.id);
            let group_start = is_group_start(msg, prev, unread_before);
            let sig = unit_signature(
                messages,
                index,
                end,
                group_start,
                day,
                unread_before,
                opts,
                album_id,
                summary_sigs,
            );
            units.push(Unit {
                start: index,
                end,
                album: album_id != 0,
                key: if album_id != 0 { album_id } else { msg.id },
                first_id: msg.id,
                sig,
                unread: unread_before,
                laid_out: 0.0,
                height: 0.0,
            });
            prev = Some(last);
            index = end;
        }
    }
}

/// 临时待发消息被服务端消息替换（updateMessageSendSucceeded）的判定。
///
/// 位置可能因排序不变仍在同一行，但 id 从临时 id 变成正式 id；这不是删除 + 新增，
/// 两者都不该触发动画。
fn outgoing_send_settled(old: &MessageView, new: &MessageView) -> bool {
    old.id != new.id
        && old.outgoing
        && new.outgoing
        && old.sending == SendingState::Sending
        && new.sending == SendingState::Sent
        && old.album_id == 0
        && new.album_id == 0
        && old.text == new.text
        && old.content.kind() == new.content.kind()
}

/// 邻行中会影响当前行分组 / 日期分隔 / 圆角的字段指纹。
fn neighbor_stamp(prev: Option<&MessageView>, next: Option<&MessageView>) -> u64 {
    let mut hasher = DefaultHasher::new();
    for (slot, message) in [prev, next].into_iter().enumerate() {
        slot.hash(&mut hasher);
        if let Some(message) = message {
            1u8.hash(&mut hasher);
            message.id.hash(&mut hasher);
            message.date.hash(&mut hasher);
            message.outgoing.hash(&mut hasher);
            message.sender.hash(&mut hasher);
            message.sender_id.hash(&mut hasher);
            message.channel_post.hash(&mut hasher);
            message.text.len().hash(&mut hasher);
            message.sender_tag.hash(&mut hasher);
            message.album_id.hash(&mut hasher);
            (message.shape() as u8).hash(&mut hasher);
        } else {
            0u8.hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// `rects` 里与 `viewport` 相交的消息中最大的 id（纯函数，便于单测）。
///
/// 只认与视口相交的行：预绘缓冲、跳转定位多画的行、整段兜底绘制都不算「看到了」。
fn highest_visible_id_in(rects: &[(i64, Rect)], viewport: Rect) -> Option<i64> {
    rects
        .iter()
        .filter(|(_, rect)| rect.intersects(viewport))
        .map(|(id, _)| *id)
        .max()
}

/// 消息列表「形状」指纹：只有它变了才重建行单元（含逐行失效签名）。
///
/// 一遍。但正文长短、回应细节只影响**那一行**的高度，而画到的行每帧都会重新量高
/// 并写回缓存，不需要靠整表重建来发现；真正需要整表重建的只有「行边界 / 分组 /
/// 日期分隔」这类结构变化。现在每帧只哈希 O(1) 的标量 + 至多 `SHAPE_SAMPLE` 条
/// 抽样消息，O(消息数) 的行单元重建被挪到数据真的变化的那一帧。
fn shape_fingerprint(
    messages: &[MessageView],
    opts: RowOpts,
    unread: Option<UnreadMarker>,
    summary_generation: u64,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    summary_generation.hash(&mut hasher);
    messages.len().hash(&mut hasher);
    messages.first().map(|message| message.id).hash(&mut hasher);
    messages.last().map(|message| message.id).hash(&mut hasher);
    opts.show_sender_name.hash(&mut hasher);
    opts.supergroup_chat.hash(&mut hasher);
    opts.self_user_id.hash(&mut hasher);
    opts.channel_chat.hash(&mut hasher);
    opts.show_sender_avatar.hash(&mut hasher);
    // 头像列有无会改变整行排版（私聊 / 机器人不出头像列），必须和 unit_signature 同口径。
    opts.show_avatar_column.hash(&mut hasher);
    opts.avatar_radius.hash(&mut hasher);
    // 气泡圆角 / 排版度量都会改变行高：指纹必须带上，否则改完设置要重进会话才生效。
    opts.bubble_radius.hash(&mut hasher);
    opts.bubble_symmetrical.hash(&mut hasher);
    opts.metrics.text.to_bits().hash(&mut hasher);
    opts.metrics.scale.to_bits().hash(&mut hasher);
    opts.metrics.media.to_bits().hash(&mut hasher);
    opts.comments_allowed.hash(&mut hasher);
    unread
        .map(|marker| (marker.count, marker.before_message_id))
        .hash(&mut hasher);
    // 抽样步长：消息窗口上限 240 条时步长是 1~4，窗口内任何一条消息的 id / 正文
    // 长度 / 类型 / 日期 / 发送者 / 相册 / 回应条数变化都会换指纹；万一漏掉，
    // 画到的行本来就每帧重新量高，最多是一次多余的缓存命中，不会画错。
    let stride = (messages.len() / SHAPE_SAMPLE).max(1);
    for message in messages.iter().step_by(stride) {
        message.id.hash(&mut hasher);
        message.text.len().hash(&mut hasher);
        message.content.kind().hash(&mut hasher);
        message.date.hash(&mut hasher);
        message.outgoing.hash(&mut hasher);
        message.channel_post.hash(&mut hasher);
        message.sender_id.hash(&mut hasher);
        message.album_id.hash(&mut hasher);
        message.reactions.len().hash(&mut hasher);
        message.reply_to.is_some().hash(&mut hasher);
        message.forward.is_some().hash(&mut hasher);
        message.inline_keyboard.len().hash(&mut hasher);
    }
    hasher.finish()
}

/// 行高失效签名：只要会影响这一行高度的字段变了，就换签名重新测量。
fn unit_signature(
    messages: &[MessageView],
    start: usize,
    end: usize,
    group_start: bool,
    day: bool,
    unread: bool,
    opts: RowOpts,
    album_id: i64,
    summary_sigs: &[u64],
) -> u64 {
    let mut hasher = DefaultHasher::new();
    for (offset, message) in messages[start..end].iter().enumerate() {
        message.id.hash(&mut hasher);
        // 摘要激活态 / 结果长度：换摘要时只有这一行的高会变。
        summary_sigs
            .get(start + offset)
            .copied()
            .unwrap_or_default()
            .hash(&mut hasher);
        message.text.hash(&mut hasher);
        message.content.kind().hash(&mut hasher);
        message.date.hash(&mut hasher);
        message.edited.hash(&mut hasher);
        // 回应行高不只由条数决定：形态（数字 vs 头像行）、是否标签、选中态都会改
        // 药丸宽高与换行行数。只哈希 len() 会让「条数没变但形态变了」的消息沿用旧行高，
        // 表现为回应区被裁掉或底部留白不对。
        message.reactions.len().hash(&mut hasher);
        message.reactions_are_tags.hash(&mut hasher);
        for reaction in &message.reactions {
            reaction.count.hash(&mut hasher);
            reaction.chosen.hash(&mut hasher);
            reaction.shows_count().hash(&mut hasher);
            reaction.recent_senders.len().hash(&mut hasher);
            reaction.paid.hash(&mut hasher);
            reaction.custom_emoji_id.hash(&mut hasher);
            reaction.emoji.hash(&mut hasher);
        }
        message.reply_to.is_some().hash(&mut hasher);
        message
            .reply_to
            .as_ref()
            .map(|reply| (reply.text.len(), reply.photo.is_some()))
            .hash(&mut hasher);
        message.forward.is_some().hash(&mut hasher);
        message.inline_keyboard.len().hash(&mut hasher);
        message.album_id.hash(&mut hasher);
        message.outgoing.hash(&mut hasher);
    }
    group_start.hash(&mut hasher);
    day.hash(&mut hasher);
    unread.hash(&mut hasher);
    opts.show_sender_name.hash(&mut hasher);
    opts.supergroup_chat.hash(&mut hasher);
    opts.self_user_id.hash(&mut hasher);
    opts.channel_chat.hash(&mut hasher);
    opts.show_sender_avatar.hash(&mut hasher);
    opts.show_avatar_column.hash(&mut hasher);
    album_id.hash(&mut hasher);
    (end - start).hash(&mut hasher);
    hasher.finish()
}

/// 没量过的高度：按内容类型给个初值。只影响滚动条比例与上方留白，不影响已画出的行。
fn estimate_height(msg: &MessageView, album: bool) -> f32 {
    if album {
        return 300.0;
    }
    match &msg.content {
        MessageContent::Text(text) => {
            // 460 宽的正文行，14pt 中文一行约 30 字。
            let chars = text.text.chars().count() as f32;
            let lines = (chars / 30.0).ceil().max(1.0);
            (44.0 + (lines - 1.0) * 21.0).min(2400.0)
        }
        MessageContent::Media(_) => 280.0,
        MessageContent::Sticker(_) => 180.0,
        MessageContent::Voice(voice) if voice.video_note => 190.0,
        MessageContent::Voice(_) => 64.0,
        MessageContent::File(_) => 86.0,
        MessageContent::Service(_) => 30.0,
        MessageContent::Contact(_) | MessageContent::Location(_) => 160.0,
        MessageContent::Poll(_) => 140.0,
        _ => 96.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::message::MessageContent;

    fn messages() -> Vec<MessageView> {
        (1..=3)
            .map(|id| MessageView {
                id,
                content: MessageContent::Text(Default::default()),
                ..Default::default()
            })
            .collect()
    }

    fn motion_text(id: i64, outgoing: bool, sending: SendingState, text: &str) -> MessageView {
        MessageView {
            id,
            outgoing,
            sending,
            date: 1_700_000_000 + id,
            text: text.to_owned(),
            content: MessageContent::Text(crate::store::message::TextContent {
                text: text.to_owned(),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    /// 按 message_view 的顺序在指定 egui 时间渲染一帧（prepare 在 run_ui 内执行，
    /// 才能像真实帧一样读到当前 `input.time`）。
    fn render_motion(
        ctx: &egui::Context,
        window: &mut RowWindow,
        messages: &[MessageView],
        now: f64,
        animate: bool,
    ) -> Vec<(i64, Rect)> {
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(800.0, 600.0),
        ));
        input.time = Some(now);
        let mut output = ctx.run_ui(input, |ui| {
            let _ = window.prepare(
                ctx,
                1,
                messages,
                RowOpts::default(),
                None,
                false,
                0.0,
                None,
                animate,
            );
            egui::ScrollArea::vertical()
                .id_salt("motion-probe")
                .auto_shrink([false, false])
                .max_height(600.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    window.show(ui, 1, messages, RowOpts::default(), None, None, false, None);
                });
        });
        output.textures_delta.clear();
        window.message_rects.clone()
    }

    #[test]
    fn new_tail_message_slides_up_then_settles() {
        let ctx = egui::Context::default();
        let mut window = RowWindow::default();
        let mut messages: Vec<MessageView> = (1..=3)
            .map(|id| motion_text(id, false, SendingState::Sent, &format!("消息 {id}")))
            .collect();
        let _ = render_motion(&ctx, &mut window, &messages, 0.0, true);
        let _ = render_motion(&ctx, &mut window, &messages, 0.05, true);
        assert!(window.motion.entering.is_empty());
        assert!(window.motion.ghosts.is_empty());

        messages.push(motion_text(4, false, SendingState::Sent, "新到的消息"));
        let early = render_motion(&ctx, &mut window, &messages, 1.0, true);
        assert_eq!(window.motion.entering.len(), 1, "尾部新消息应入场");
        assert_eq!(window.motion.entering[0].key.id, 4);
        let early_top = early
            .iter()
            .find(|(id, _)| *id == 4)
            .map(|(_, rect)| rect.top())
            .expect("新消息应画出");
        let late = render_motion(&ctx, &mut window, &messages, 2.0, true);
        let late_rect = late
            .iter()
            .find(|(id, _)| *id == 4)
            .map(|(_, rect)| *rect)
            .expect("动画结束后新消息仍在");
        assert!(
            early_top > late_rect.top() + 20.0,
            "新消息应从下方滑入：起点 {early_top:.1}，终点 {:.1}",
            late_rect.top()
        );
        assert!(window.motion.entering.is_empty(), "250ms 后动画应结束");
        assert!(window.motion.ghosts.is_empty());
    }

    #[test]
    fn removing_visible_message_spawns_then_expires_dust_ghost() {
        let ctx = egui::Context::default();
        let mut window = RowWindow::default();
        let messages: Vec<MessageView> = (1..=3)
            .map(|id| motion_text(id, false, SendingState::Sent, &format!("消息 {id}")))
            .collect();
        let _ = render_motion(&ctx, &mut window, &messages, 0.0, true);
        let _ = render_motion(&ctx, &mut window, &messages, 0.05, true);

        let remaining: Vec<MessageView> = messages
            .iter()
            .filter(|message| message.id != 2)
            .cloned()
            .collect();
        let _ = render_motion(&ctx, &mut window, &remaining, 1.0, true);
        assert_eq!(window.motion.ghosts.len(), 1, "删除应留下尘埃幽灵");
        assert_eq!(window.motion.ghosts[0].line.key.id, 2);
        assert!(window.motion.entering.is_empty(), "删除不应触发入场");

        let _ = render_motion(&ctx, &mut window, &remaining, 1.5, true);
        assert_eq!(window.motion.ghosts.len(), 1, "0.5s 时尘埃仍在飞");
        let _ = render_motion(
            &ctx,
            &mut window,
            &remaining,
            1.0 + motion::DUST_MAX_AGE_SECS as f64 + 0.05,
            true,
        );
        assert!(window.motion.ghosts.is_empty(), "尘埃寿命结束后必须清空");
    }

    #[test]
    fn suppressed_frames_do_not_turn_reflow_into_ghosts_or_entries() {
        let ctx = egui::Context::default();
        let mut window = RowWindow::default();
        let messages: Vec<MessageView> = (1..=3)
            .map(|id| motion_text(id, false, SendingState::Sent, &format!("消息 {id}")))
            .collect();
        let _ = render_motion(&ctx, &mut window, &messages, 0.0, true);
        let _ = render_motion(&ctx, &mut window, &messages, 0.05, true);

        let mut changed: Vec<MessageView> = messages.iter().take(1).cloned().collect();
        changed.push(motion_text(9, false, SendingState::Sent, "跳转后的窗口"));
        let _ = render_motion(&ctx, &mut window, &changed, 1.0, false);
        assert!(window.motion.ghosts.is_empty(), "跳转换窗不能吹散旧消息");
        assert!(window.motion.entering.is_empty(), "跳转换窗不能播放入场");
    }

    #[test]
    fn older_page_prepend_is_not_an_entrance() {
        let ctx = egui::Context::default();
        let mut window = RowWindow::default();
        let mut messages: Vec<MessageView> = (100..=101)
            .map(|id| motion_text(id, false, SendingState::Sent, &format!("消息 {id}")))
            .collect();
        let _ = render_motion(&ctx, &mut window, &messages, 0.0, true);
        let _ = render_motion(&ctx, &mut window, &messages, 0.05, true);

        messages.insert(0, motion_text(50, false, SendingState::Sent, "更旧的一页"));
        let _ = render_motion(&ctx, &mut window, &messages, 1.0, true);
        assert!(window.motion.entering.is_empty(), "历史补页不是新消息");
        assert!(window.motion.ghosts.is_empty());
    }

    #[test]
    fn pending_send_replaced_by_final_id_does_not_dust_or_reenter() {
        let ctx = egui::Context::default();
        let mut window = RowWindow::default();
        let baseline = vec![
            motion_text(1, false, SendingState::Sent, "上一条"),
            motion_text(2, true, SendingState::Sending, "正在发送"),
        ];
        let _ = render_motion(&ctx, &mut window, &baseline, 0.0, true);
        let _ = render_motion(&ctx, &mut window, &baseline, 0.05, true);

        let settled = vec![
            motion_text(1, false, SendingState::Sent, "上一条"),
            motion_text(3, true, SendingState::Sent, "正在发送"),
        ];
        let _ = render_motion(&ctx, &mut window, &settled, 1.0, true);
        assert!(window.motion.ghosts.is_empty(), "发送落定不是删除");
        assert!(window.motion.entering.is_empty(), "发送落定不是新消息");
    }

    #[test]
    fn first_frame_population_does_not_animate_every_row() {
        let ctx = egui::Context::default();
        let mut window = RowWindow::default();
        let messages: Vec<MessageView> = (1..=3)
            .map(|id| motion_text(id, false, SendingState::Sent, &format!("消息 {id}")))
            .collect();
        let _ = render_motion(&ctx, &mut window, &messages, 0.0, true);
        assert!(window.motion.entering.is_empty(), "首帧只建立基线");
        assert!(window.motion.ghosts.is_empty());
    }

    #[test]
    fn clear_drops_anchor_and_rect_cache() {
        let mut window = RowWindow::default();
        window.message_rects.push((
            7,
            Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(10.0, 10.0)),
        ));
        window.anchor = Some(Anchor {
            album: false,
            id: 7,
            message_id: 7,
            offset_in_row: 2.0,
            row_top: 0.0,
        });
        window.clear();
        assert!(window.visible_anchor().is_none());
        assert!(window.message_rect(7).is_none());
    }

    fn resize_messages() -> Vec<MessageView> {
        (1..=60)
            .map(|id| {
                let len = 20 + ((id as usize) * 37) % 220;
                let text: String = (0..len)
                    .map(|i| if i % 17 == 0 { '\n' } else { '字' })
                    .collect();
                MessageView {
                    id,
                    text,
                    content: MessageContent::Text(Default::default()),
                    ..Default::default()
                }
            })
            .collect()
    }

    fn render_chat(
        ctx: &egui::Context,
        window: &mut RowWindow,
        messages: &[MessageView],
        width: f32,
        offset: Option<f32>,
    ) -> Vec<(i64, egui::Rect)> {
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(width, 700.0),
        ));
        let mut output = ctx.run_ui(input, |ui| {
            let mut area = egui::ScrollArea::vertical()
                .id_salt("resize-probe")
                .auto_shrink([false, false])
                .max_height(700.0);
            if let Some(offset) = offset {
                area = area.vertical_scroll_offset(offset);
            }
            area.show(ui, |ui| {
                window.show(ui, 1, messages, RowOpts::default(), None, None, false, None);
            });
        });
        output.textures_delta.clear();
        window.message_rects.clone()
    }

    /// 拖动会话列表与消息区之间的分界线（内容宽度逐帧变化）时，视口顶部那条消息必须
    /// 钉在原位：整表作废行高会让留白跳几百像素，用绝对位置的滚动目标纠偏会自我放大
    /// 让列表持续往上滑——两者都会让消息在拖动时剧烈跳动。
    #[test]
    fn width_drag_keeps_top_message_steady() {
        let ctx = egui::Context::default();
        let mut window = RowWindow::default();
        let messages = resize_messages();
        // 先滚到中段并跑几帧，让视口附近的行高都是实际值（真实拖动分界线前的状态）。
        let _ = render_chat(&ctx, &mut window, &messages, 1100.0, Some(900.0));
        for _ in 0..12 {
            let _ = render_chat(&ctx, &mut window, &messages, 1100.0, None);
        }
        let before = render_chat(&ctx, &mut window, &messages, 1100.0, None);
        let (anchor_id, baseline) = before
            .iter()
            .find(|(_, rect)| rect.top() >= 0.0)
            .map(|(id, rect)| (*id, rect.top()))
            .expect("视口里至少画出一条消息");
        let mut width = 1100.0f32;
        for _ in 0..20 {
            width -= 5.0;
            let rects = render_chat(&ctx, &mut window, &messages, width, None);
            let top = rects
                .iter()
                .find(|(id, _)| *id == anchor_id)
                .map(|(_, rect)| rect.top());
            assert!(
                top.is_some_and(|top| (top - baseline).abs() <= 2.0),
                "拖动到 {width} 宽时视口顶部那条消息跳了：基线 {baseline:.1}，现在 {top:?}"
            );
        }
    }

    #[test]
    fn context_layout_records_real_rects_without_callback() {
        let ctx = egui::Context::default();
        let mut window = RowWindow::default();
        let messages = messages();
        let mut panel_height = 0.0;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            window.show(
                ui,
                1,
                &messages,
                RowOpts::default(),
                None,
                Some(1),
                false,
                None,
            );
            panel_height = ui.min_rect().height();
        });
        output.textures_delta.clear();
        let heights: Vec<f32> = (1..=3)
            .map(|id| {
                window
                    .message_rect(id)
                    .expect("every drawn message has a rect")
                    .height()
            })
            .collect();
        assert_eq!(heights.len(), messages.len());
        let measured: f32 = heights.iter().sum();
        assert!((window.last_total_height() - measured).abs() < 0.1);
        // 面板高度由行游标推进累加；行内自绘（头像贴底、日期分隔外边距等）可能让
        // min_rect 略大于光标推进，这里只校验面板覆盖全部行且不虚高。
        assert!(
            panel_height + 8.0 >= measured,
            "panel {panel_height} 小于测得行高之和 {measured}"
        );
        assert!(
            panel_height <= measured + 4.0 * messages.len() as f32,
            "panel {panel_height} 明显高于测得行高之和 {measured}"
        );
        assert!(window.last_total_height() > 0.0);
    }

    /// 补一页更旧的消息、并裁掉最新的一页时，视口顶部那条消息必须钉在原位。
    ///
    /// 上翻补页时行单元重建 + 上方新行只有估计高度，列表会跳一下。
    /// 这里用「前面接 40 条更旧消息 + 尾部裁 40 条」实现 merge + trim，
    /// 屏幕 y 不变，并且连续几帧不漂移。
    #[test]
    fn page_prepend_keeps_viewport_row_steady() {
        fn view(id: i64, repeats: usize) -> MessageView {
            MessageView {
                id,
                text: "正文".repeat(repeats),
                content: MessageContent::Text(Default::default()),
                date: 1_700_000_000 + id,
                ..Default::default()
            }
        }

        let ctx = egui::Context::default();
        let mut window = RowWindow::default();
        let mut messages: Vec<MessageView> = (41..=280)
            .map(|id| view(id, (id as usize % 7) * 6 + 4))
            .collect();

        // 一帧的渲染探针：画到的消息矩形 + 本帧滚动几何。
        struct Trace {
            rects: Vec<(i64, egui::Rect)>,
            offset: f32,
            content: f32,
            viewport: f32,
        }

        // 按 message_view.rs 的顺序渲染一帧：先 `prepare()` 拿 `shift`，再按
        // 「上一帧 offset + shift」覆盖本帧偏移（`vertical_scroll_offset` 在
        // `ScrollArea::begin` 里生效，本帧布局即对齐）。`seek` 只用于第一帧定位。
        fn render_trace(
            ctx: &egui::Context,
            window: &mut RowWindow,
            messages: &[MessageView],
            seek: Option<f32>,
            last_offset: &mut f32,
        ) -> Trace {
            let previous = *last_offset;
            let shift = window.prepare(
                ctx,
                1,
                messages,
                RowOpts::default(),
                None,
                false,
                0.0,
                Some(previous),
                false,
            );
            let mut input = egui::RawInput::default();
            input.screen_rect = Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100.0, 700.0),
            ));
            let mut probe = (0.0f32, 0.0f32, 0.0f32);
            let mut output = ctx.run_ui(input, |ui| {
                let mut area = egui::ScrollArea::vertical()
                    .id_salt("resize-probe")
                    .auto_shrink([false, false])
                    .max_height(700.0);
                if let Some(seek) = seek {
                    area = area.vertical_scroll_offset(seek);
                } else {
                    area = area.vertical_scroll_offset((previous + shift).max(0.0));
                }
                let out = area.show(ui, |ui| {
                    window.show(ui, 1, messages, RowOpts::default(), None, None, false, None);
                });
                probe = (
                    out.state.clamped_offset().y,
                    out.content_size.y,
                    out.inner_rect.height(),
                );
            });
            output.textures_delta.clear();
            *last_offset = probe.0;
            Trace {
                rects: window.message_rects.clone(),
                offset: probe.0,
                content: probe.1,
                viewport: probe.2,
            }
        }

        // 视口滚出 [0, 内容总高 - 视口高] 就意味着滚过了末尾（或反过来露白）：
        // 内容总高变化时把视口推出绘制窗口，是「补页后整段跳一下」的另一面。
        fn assert_viewport_inside(trace: &Trace, frame: usize) {
            let max_scroll = (trace.content - trace.viewport).max(0.0);
            assert!(
                trace.offset >= -0.5 && trace.offset <= max_scroll + 0.5,
                "第 {frame} 帧视口被推出绘制窗口：offset={:.1} 允许 [0, {max_scroll:.1}]",
                trace.offset
            );
        }

        // 先滚到中段并跑几帧：视口附近的行高都是实际值（真实上翻补页前的状态）。
        let mut last_offset = 0.0f32;
        let _ = render_trace(&ctx, &mut window, &messages, Some(900.0), &mut last_offset);
        let mut trace = render_trace(&ctx, &mut window, &messages, None, &mut last_offset);
        for _ in 0..12 {
            trace = render_trace(&ctx, &mut window, &messages, None, &mut last_offset);
        }
        let (anchor_id, baseline) = trace
            .rects
            .iter()
            .find(|(_, rect)| rect.top() >= 0.0)
            .map(|(id, rect)| (*id, rect.top()))
            .expect("视口里至少画出一条消息");
        let content_before = trace.content;

        // merge_messages + trim_message_window：前面接一页更旧的，尾部裁掉同样多条最新的。
        let mut merged: Vec<MessageView> = (1..=40).map(|id| view(id, 3)).collect();
        merged.extend(messages.drain(..));
        merged.truncate(240);

        // 补页当帧：锚点消息必须还在屏幕同一位置（不能「先整段下滑、下一帧再跳回来」）。
        let mut after = render_trace(&ctx, &mut window, &merged, None, &mut last_offset);
        let top = after
            .rects
            .iter()
            .find(|(id, _)| *id == anchor_id)
            .map(|(_, rect)| rect.top())
            .unwrap_or(f32::NAN);
        assert!(
            !top.is_nan(),
            "补页当帧锚点消息 {anchor_id} 没被画出来（视口跑到别处去了）"
        );
        assert!(
            (top - baseline).abs() <= 2.0,
            "补页当帧视口顶部消息跳了：基线 {baseline:.1} → 现在 {top:.1}"
        );
        assert!(
            (after.content - content_before).abs() > 1.0,
            "回归用例必须真的改变内容总高：{content_before:.1} → {:.1}",
            after.content
        );
        assert_viewport_inside(&after, 0);

        for frame in 1..=6 {
            after = render_trace(&ctx, &mut window, &merged, None, &mut last_offset);
            let top = after
                .rects
                .iter()
                .find(|(id, _)| *id == anchor_id)
                .map(|(_, rect)| rect.top())
                .unwrap_or(f32::NAN);
            assert!(
                !top.is_nan(),
                "补页后第 {frame} 帧锚点消息 {anchor_id} 掉出绘制窗口"
            );
            assert!(
                (top - baseline).abs() <= 2.0,
                "补页后第 {frame} 帧视口顶部消息漂移了：基线 {baseline:.1} → 现在 {top:.1}"
            );
            assert_viewport_inside(&after, frame);
        }
    }

    /// 列表形状指纹：同样的列表必须稳定；结构变化（条数 / id / 相册 / 日期 / 摘要态）
    /// 必须换指纹，否则行单元与行高缓存会拿旧结构继续排版。
    #[test]
    fn shape_fingerprint_tracks_structure_changes() {
        let opts = RowOpts::default();
        let messages = messages();
        let baseline = shape_fingerprint(&messages, opts, None, 0);
        assert_eq!(baseline, shape_fingerprint(&messages, opts, None, 0));

        // 条数（行边界变了）
        let mut appended = messages.clone();
        appended.push(MessageView {
            id: 9,
            content: MessageContent::Text(Default::default()),
            ..Default::default()
        });
        assert_ne!(baseline, shape_fingerprint(&appended, opts, None, 0));

        // 相册 id：相邻媒体会并成一行
        let mut album = messages.clone();
        album[1].album_id = 77;
        assert_ne!(baseline, shape_fingerprint(&album, opts, None, 0));

        // 日期：跨天要插日期分隔并影响分组
        let mut dated = messages.clone();
        dated[2].date = 1_700_000_000;
        assert_ne!(baseline, shape_fingerprint(&dated, opts, None, 0));

        // 正文长度（抽样里带）：换行数 → 行高
        let mut longer = messages.clone();
        longer[0].text = "更长的正文".repeat(40);
        assert_ne!(baseline, shape_fingerprint(&longer, opts, None, 0));

        // 摘要代数（摘要状态不在 MessageView 上，每帧写进 egui 临时数据）
        assert_ne!(baseline, shape_fingerprint(&messages, opts, None, 7));
    }

    /// 空闲帧不重建行单元：列表没变时每帧只跑 O(1) 形状指纹。
    #[test]
    fn idle_frames_do_not_rebuild_units() {
        let ctx = egui::Context::default();
        let mut window = RowWindow::default();
        let messages = resize_messages();
        let _ = render_chat(&ctx, &mut window, &messages, 1100.0, Some(0.0));
        let built = window.units_built();
        assert_eq!(built, 1, "首帧应只重建一次行单元");
        for _ in 0..5 {
            let _ = render_chat(&ctx, &mut window, &messages, 1100.0, None);
        }
        assert_eq!(window.units_built(), built, "列表没变时不该重建行单元");
        let mut appended = messages.clone();
        appended.push(MessageView {
            id: 61,
            text: "新消息".to_string(),
            content: MessageContent::Text(Default::default()),
            ..Default::default()
        });
        let _ = render_chat(&ctx, &mut window, &appended, 1100.0, None);
        assert!(
            window.units_built() > built,
            "追加消息必须重建行单元（否则新行排不进去）"
        );
    }

    /// 已读上报只认「真正落在视口里」的行：预绘缓冲、跳转多画的行、输入条下面的
    /// 行都不算看到了。
    ///
    #[test]
    fn visible_max_id_only_counts_rows_inside_the_viewport() {
        let row = |id: i64, top: f32, height: f32| {
            (
                id,
                Rect::from_min_size(pos2(0.0, top), egui::vec2(300.0, height)),
            )
        };
        let rects = vec![
            row(1, -500.0, 80.0), // 视口上方的预绘缓冲
            row(2, -40.0, 80.0),  // 上半条已经露出来
            row(3, 100.0, 80.0),  // 完全可见
            row(4, 570.0, 80.0),  // 完全落在输入条下面（视口底 = 560）
            row(5, 900.0, 80.0),  // 视口下方的预绘缓冲
        ];
        let viewport = Rect::from_min_max(pos2(0.0, 0.0), pos2(1000.0, 560.0));
        assert_eq!(highest_visible_id_in(&rects, viewport), Some(3));
        assert_eq!(
            highest_visible_id_in(&rects, Rect::NOTHING),
            None,
            "空视口不能报「看到了」"
        );
        let below = Rect::from_min_max(pos2(0.0, 1000.0), pos2(1000.0, 1200.0));
        assert_eq!(highest_visible_id_in(&rects, below), None);
    }

    /// 加载更新的一页（尾部追加新消息）时，没贴底的手动滚动位置不能被拽动。
    ///
    /// 新消息加载时列表会抖一下 / 跳一段距离。追加只改下方内容，
    /// 锚点行必须原地不动，而且随后几帧不能漂移。
    #[test]
    fn appending_messages_keeps_scrolled_view_steady() {
        fn view(id: i64) -> MessageView {
            MessageView {
                id,
                text: "正文".repeat((id as usize % 5) * 8 + 12),
                content: MessageContent::Text(Default::default()),
                date: 1_700_000_000 + id,
                ..Default::default()
            }
        }
        fn render(
            ctx: &egui::Context,
            window: &mut RowWindow,
            messages: &[MessageView],
            seek: Option<f32>,
            last: &mut f32,
        ) -> Vec<(i64, egui::Rect)> {
            let previous = *last;
            let shift = window.prepare(
                ctx,
                1,
                messages,
                RowOpts::default(),
                None,
                false,
                0.0,
                Some(previous),
                false,
            );
            let mut input = egui::RawInput::default();
            input.screen_rect = Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100.0, 700.0),
            ));
            let mut probe = 0.0f32;
            let mut output = ctx.run_ui(input, |ui| {
                let mut area = egui::ScrollArea::vertical()
                    .id_salt("append-probe")
                    .auto_shrink([false, false])
                    .max_height(700.0);
                if let Some(seek) = seek {
                    area = area.vertical_scroll_offset(seek);
                } else if shift.abs() > 0.5 {
                    area = area.vertical_scroll_offset((previous + shift).max(0.0));
                }
                let out = area.show(ui, |ui| {
                    window.show(ui, 1, messages, RowOpts::default(), None, None, false, None);
                });
                probe = out.state.clamped_offset().y;
            });
            output.textures_delta.clear();
            *last = probe;
            window.message_rects.clone()
        }

        let ctx = egui::Context::default();
        let mut window = RowWindow::default();
        let mut messages: Vec<MessageView> = (1..=120).map(view).collect();
        let mut last = 0.0f32;
        let _ = render(&ctx, &mut window, &messages, Some(600.0), &mut last);
        for _ in 0..12 {
            let _ = render(&ctx, &mut window, &messages, None, &mut last);
        }
        let rects = render(&ctx, &mut window, &messages, None, &mut last);
        let (anchor_id, baseline) = rects
            .iter()
            .find(|(_, rect)| rect.top() >= 0.0)
            .map(|(id, rect)| (*id, rect.top()))
            .expect("视口里至少画出一条消息");

        // 补新页：尾部接 40 条更新的消息。
        for id in 121..=160 {
            messages.push(view(id));
        }
        let after = render(&ctx, &mut window, &messages, None, &mut last);
        let top = after
            .iter()
            .find(|(id, _)| *id == anchor_id)
            .map(|(_, rect)| rect.top())
            .unwrap_or(f32::NAN);
        assert!(
            (top - baseline).abs() <= 2.0,
            "追加新消息后锚点行跳了：基线 {baseline:.1} → {top:.1}"
        );
        for frame in 1..=4 {
            let more = render(&ctx, &mut window, &messages, None, &mut last);
            let top = more
                .iter()
                .find(|(id, _)| *id == anchor_id)
                .map(|(_, rect)| rect.top())
                .unwrap_or(f32::NAN);
            assert!(
                (top - baseline).abs() <= 2.0,
                "追加后第 {frame} 帧锚点行漂移：基线 {baseline:.1} → {top:.1}"
            );
        }
    }

    /// 摘要状态不落在 `MessageView` 上：指纹必须显式带上它，否则摘要展开 /
    /// 结果异步回来时行高缓存不会重测。
    #[test]
    fn summary_fingerprint_follows_overlay() {
        use crate::ui::pages::message::summary::{self, SummaryOverlay};
        let ctx = egui::Context::default();
        let empty = summary::fingerprint(&ctx);
        let mut entry = crate::store::summary::MessageSummary::default();
        entry.active = true;
        summary::set(
            &ctx,
            SummaryOverlay {
                entries: vec![(7, entry)],
            },
        );
        let changed = summary::fingerprint(&ctx);
        assert_ne!(empty, changed, "摘要出现必须改变指纹");
        assert_eq!(changed, summary::fingerprint(&ctx), "同一份快照指纹稳定");
    }

    #[test]
    fn scrolling_up_from_bottom_keeps_measured_rows_steady() {
        fn view(id: i64) -> MessageView {
            let lines = 1 + (id as usize % 4) * 12;
            let text = (0..lines)
                .map(|line| format!("第 {line} 行正文"))
                .collect::<Vec<_>>()
                .join("\n");
            MessageView {
                id,
                text,
                content: MessageContent::Text(Default::default()),
                date: 1_700_000_000 + id,
                ..Default::default()
            }
        }

        let ctx = egui::Context::default();
        let mut window = RowWindow::default();
        let messages: Vec<MessageView> = (1..=160).map(view).collect();

        fn render(
            ctx: &egui::Context,
            window: &mut RowWindow,
            messages: &[MessageView],
            previous: f32,
            seek: Option<f32>,
        ) -> (f32, Vec<(i64, egui::Rect)>) {
            let shift = window.prepare(
                ctx,
                1,
                messages,
                RowOpts::default(),
                None,
                false,
                0.0,
                Some(previous),
                false,
            );
            let mut input = egui::RawInput::default();
            input.screen_rect = Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            ));
            let mut offset = 0.0f32;
            let mut output = ctx.run_ui(input, |ui| {
                let mut area = egui::ScrollArea::vertical()
                    .id_salt("up-probe")
                    .auto_shrink([false, false])
                    .max_height(700.0);
                if let Some(seek) = seek {
                    area = area.vertical_scroll_offset(seek);
                } else {
                    area = area.vertical_scroll_offset((previous + shift).max(0.0));
                }
                let out = area.show(ui, |ui| {
                    window.show(ui, 1, messages, RowOpts::default(), None, None, false, None);
                });
                offset = out.state.clamped_offset().y;
            });
            output.textures_delta.clear();
            (offset, window.message_rects.clone())
        }

        // 先到最底部，跑几帧让底部附近的行高成为实测值。
        let (mut offset, _) = render(&ctx, &mut window, &messages, 0.0, Some(1_000_000.0));
        for _ in 0..8 {
            let (next, _) = render(&ctx, &mut window, &messages, offset, None);
            offset = next;
        }

        let mut previous: Option<(i64, f32)> = None;
        for frame in 0..20 {
            let wheel = 137.0;
            let (next, rects) = render(
                &ctx,
                &mut window,
                &messages,
                (offset - wheel).max(0.0),
                None,
            );
            let tracked = rects
                .iter()
                .find(|(_, rect)| rect.top() >= -0.5)
                .map(|(id, rect)| (*id, rect.top()));
            if let Some((prev_id, prev_top)) = previous {
                let current = rects.iter().find(|(row_id, _)| *row_id == prev_id);
                let (_, rect) = current.unwrap_or_else(|| {
                    panic!(
                        "上滚第 {frame} 帧把上一帧的视口顶部消息 {prev_id} 跳过了：offset {offset:.1} -> {next:.1}"
                    )
                });
                // 用户实际滚了 `wheel`：偏移里的 shift 是内部补测补偿，会与行位
                // 变化相消，不应算进可见位移。
                let expected = prev_top + wheel;
                assert!(
                    (rect.top() - expected).abs() <= 2.0,
                    "上滚第 {frame} 帧消息 {prev_id} 跳动：{prev_top:.1} -> {:.1}，按滚动量 {wheel:.1} 应为 {expected:.1}，offset {offset:.1} -> {next:.1}",
                    rect.top()
                );
            }
            previous = tracked;
            offset = next;
        }
    }
}
