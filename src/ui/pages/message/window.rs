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

use crate::store::message::{MessageContent, MessageView, SendingState};
use crate::theme;
use crate::ui::components::icons::{self, Icon};

use super::jump::{self, UnreadMarker};
use super::motion::{self, EnterAnim};
use super::ton_transfer;
use super::{
    album_group_id, album_row, context_pos, day_index, is_centered_message, is_group_start, row,
    row_with_gutter, set_avatar_radius, text_selection, Neighbors, RowOpts,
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
/// 多选时每条消息在气泡外侧让出的勾选槽宽度。
const SELECTION_GUTTER: f32 = 36.0;

/// 勾选圆：未选是空心玻璃圆，选中是主题色实心 + 白勾；悬停时空心圆描边换成主题色。
fn paint_selection_check(ui: &Ui, rect: Rect, selected: bool, hovered: bool) {
    let center = rect.center();
    if selected {
        ui.painter().circle_filled(center, 12.0, theme::brand());
        icons::paint(ui, Icon::Check, rect.shrink(5.0), theme::on_brand());
        return;
    }
    let (fill, stroke) = if hovered {
        (theme::brand_soft(), theme::brand())
    } else {
        (theme::message_glass_surface(), theme::text_faint())
    };
    ui.painter().circle_filled(center, 12.0, fill);
    ui.painter()
        .circle_stroke(center, 11.25, egui::Stroke::new(1.5, stroke));
}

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
    /// 连续入场序列开始前的滚动偏移。贴底滚动增量只在下一帧才写回，
    /// 入场位移必须按“实际已经发生的滚动增量”计算，不能按估算行高硬推。
    bottom_scroll_base: Option<f32>,
}

impl MessageMotion {
    fn clear(&mut self) {
        *self = Self::default();
    }

    fn cancel_entering(&mut self) {
        self.entering.clear();
        self.bottom_scroll_base = None;
    }

    fn prune(&mut self, now: f64, live: impl Fn(RowKey) -> bool) {
        self.entering
            .retain(|entry| live(entry.key) && entry.anim.progress(now) < 1.0);
        self.ghosts
            .retain(|ghost| now - ghost.start < motion::DUST_MAX_AGE_SECS as f64);
        if self.entering.is_empty() {
            self.bottom_scroll_base = None;
        }
    }

    /// 新消息入场时给所有已绘制行的视觉补偿。
    ///
    /// 贴底滚动区的 offset 要到帧末才跳到新底部，所以这里只补“实际已经发生的
    /// 滚动增量”减去“动画已释放的距离”：首帧滚动尚未移动时为 0，下一帧滚动
    /// 跳到新底部后再平滑衰减到 0。内容不足一屏、没有滚动增量时同样为 0，
    /// 不会让旧消息无意义地下移再回弹。
    fn push_shift(&self, now: f64, spacing: f32, current_offset: Option<f32>) -> f32 {
        let (Some(base), Some(offset)) = (self.bottom_scroll_base, current_offset) else {
            return 0.0;
        };
        let total: f32 = self
            .entering
            .iter()
            .map(|entry| entry.anim.height + spacing)
            .sum();
        let applied = (offset - base).max(0.0).min(total);
        let animated: f32 = self
            .entering
            .iter()
            .map(|entry| (entry.anim.height + spacing) * entry.anim.progress(now))
            .sum();
        (applied - animated).max(0.0)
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
    /// 本帧已绘制消息的实际矩形，供定位与本地锚点使用。
    message_rects: Vec<(i64, Rect)>,
    /// 译文展示模式（0 弹窗 / 1 气泡内附加 / 2 原位替换）。
    ///
    /// 只有**模式**变化才需要整表重测：单条译文到达只影响它自己那一行。
    translation_mode: usize,
    /// 列表形状指纹：没变时直接复用上一帧的行单元（见 [`shape_fingerprint`]）。
    units_key: Option<u64>,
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
    /// 本帧是否真正跟随末尾：只有贴在末尾看消息时，新消息才把可见行推上去；
    /// 在历史位置阅读时新消息不得让当前画面产生位移。
    motion_follow_bottom: bool,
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
        self.message_rects.clear();
        self.units_key = None;
        self.prepared = false;
        self.top_inset = 0.0;
        self.previous_layout.clear();
        self.last_offset = None;
        self.scrolling = false;
        self.full_frames = 0;
        self.motion.clear();
        self.motion_enabled = false;
        self.motion_follow_bottom = false;
    }

    /// 首屏揭示后解除「上一帧滚动由定位决定」的补偿封锁：揭示后的第一帧
    /// 若恰好有 auto-fill 旧页落地，必须照常按上一帧布局做锚点补偿。
    pub fn clear_anchor_stuck(&mut self) {
        self.anchor_stuck = false;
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
    /// - `follow_bottom` = 当前确实在末尾跟随新消息（`at_bottom` / `stick_to_bottom`）。
    ///   只有此时才播新消息入场；历史位置阅读时到达的新消息只更新行高，不做推移动画。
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
        follow_bottom: bool,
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
        self.motion_follow_bottom = animate && follow_bottom;
        if !self.motion_follow_bottom {
            self.motion.cancel_entering();
        }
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
            self.units_key = None;
            self.top_inset = 0.0;
            self.previous_layout.clear();
            self.last_offset = None;
            self.scrolling = false;
            self.full_frames = 0;
            self.motion.clear();
            self.motion_follow_bottom = false;
        }
        if messages.is_empty() {
            // 列表清空：行单元缓存不能留着（下次消息窗口长度可能恰好相同）。
            self.units_key = None;
            self.units.clear();
            self.previous_layout.clear();
            self.motion.clear();
            self.motion_follow_bottom = false;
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
        let units_key = shape_fingerprint(
            messages,
            opts,
            unread,
            summary_generation,
            crate::store::community::revision(),
        );
        let rebuild_units = self.units_key != Some(units_key);
        let mut previous_units = Vec::new();
        if rebuild_units {
            self.units_key = Some(units_key);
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
                .is_some_and(|message| !is_centered_message(message));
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
        // 入场时整段可见行会向下借位再归零，只有正处于末尾跟随状态的用户才应该看到它。
        // 在历史位置阅读时收到新消息：新行照常入列、行高照常更新，但不启动入场，
        // 不能把当前视口里的消息整体向下推。
        let baseline = self.motion.last_message_id;
        if baseline > 0 && self.motion_follow_bottom {
            self.motion
                .entering
                .retain(|entry| entry.anim.progress(now) < 1.0);
            if self.motion.entering.is_empty() {
                self.motion.bottom_scroll_base = None;
            }
            let mut added = false;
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
                    added = true;
                }
            }
            if added && self.motion.bottom_scroll_base.is_none() {
                self.motion.bottom_scroll_base = self.last_offset;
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
        selection: Option<&super::actions::MessageSelection>,
        // 本帧滚动位置是否由 egui 决定（跟随末尾 / 一键到底 / 首屏定位 / 跳转等待）：
        // 这些帧里「视口顶部蹭到的行」不代表真实滚动位置，锚定校正要跳过，下一帧也
        // 先不补（见 `anchor_stuck`），否则离开这些模式的第一帧会被一个假锚点拉一下
        // 否则消息加载完的瞬间整段列表会跳一段距离。
        stick_to_bottom: bool,
        mut on_context: Option<&mut dyn FnMut(i64, Rect, Pos2)>,
        mut on_select_album: Option<&mut dyn FnMut(&[i64])>,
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
            self.motion_follow_bottom = false;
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

        let motion_enabled = self.motion_enabled;
        let motion_follow_bottom = self.motion_follow_bottom;
        let mut old_visible = if motion_enabled {
            std::mem::take(&mut self.motion.visible)
        } else {
            Vec::new()
        };
        let mut new_visible: Vec<LineSnapshot> = Vec::new();
        let spacing_y = ui.spacing().item_spacing.y;
        // 新消息入场时整段可见行向下借位再归零（列表偏移从内容增量平滑回到 0）。
        let push_shift = if motion_follow_bottom {
            self.motion.push_shift(now, spacing_y, self.last_offset)
        } else {
            0.0
        };

        // 视口在「内容坐标」里的范围：ui.cursor() 是屏幕坐标，减去内容起点即可。
        let content_top = ui.cursor().min.y;
        let clip = ui.clip_rect();
        let visible_top = clip.min.y - content_top;
        let visible_bottom = clip.max.y - content_top;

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
            let enter = motion_follow_bottom
                .then(|| self.motion.entering_for(key).copied())
                .flatten();
            let enter_alpha = enter.map(|anim| anim.alpha(now)).unwrap_or(1.0);
            let enter_x = enter.map(|anim| anim.horizontal_shift(now)).unwrap_or(0.0);
            let draw_left = rect_left + enter_x;
            let draw_top = before + push_shift;
            // 多选：每条可选择的非居中消息都在气泡外侧让出 36pt 勾选槽；入站让左侧、
            // 出站让右侧，圆勾始终贴在对应气泡旁。旧实现没有选中态，只能靠右键盲选。
            let unit_messages = &messages[unit.start..unit.end];
            let album: Vec<&MessageView> = if unit.album {
                unit_messages.iter().collect()
            } else {
                Vec::new()
            };
            let row_selectable = selection.is_some()
                && unit_messages
                    .iter()
                    .all(|message| !is_centered_message(message));
            // 相册的行单元由多条独立 message 组成：多选时每个成员各自一个勾选圆，
            // 非相册消息仍是一行一个勾选圆。
            let single_selectable = row_selectable && !unit.album;
            // 一条相册角色里不止一个成员时，底部另给一次全选框，所以同样要让出 36pt 槽。
            let album_select_all = row_selectable && unit.album && unit_messages.len() > 1;
            let row_selected = single_selectable
                && selection.is_some_and(|selection| {
                    unit_messages
                        .iter()
                        .all(|message| selection.contains(message.id))
                });
            let row_outgoing = unit_messages
                .first()
                .is_some_and(|message| message.outgoing);
            // 非相册的单圆占气泡中部槽位，相册的多选槽留作底部一次全选；
            // 每个相册成员自己的勾选圆压在该成员矩形右上角。
            let selection_gutter = if single_selectable || album_select_all {
                SELECTION_GUTTER
            } else {
                0.0
            };
            // 选中态只画气泡旁的勾选圆，不铺整行 / 气泡底色。
            // 视口内的行按上一帧槽位高度参与本帧排版：实测值先写缓存，等它离开
            // 视口（滚出上/下边界）再采用；视口上方的行由 `prepare()` 在布局前
            // 把高度差补进滚动偏移，所以可以直接用最新值。否则本帧测出「比估计
            // 高/矮」会立刻把后面的行推走一截，看起来就是上滚时消息抖动、跳行。
            // 判定必须和 prepare() 的 new_top（用 unit.height）同一口径：还按旧槽位算
            // 会在上一帧已实测变矮的行上误判「仍在视口内」，hold 把它又按旧槽位撑开，
            // 整段下方内容先下跳再回来。
            let above_viewport = layout_top + unit.height + spacing_y <= visible_top + 0.5;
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
            let break_before = unit.unread || prev.is_some_and(|m| album_group_id(m) != 0);
            let break_after = next.is_some_and(|m| {
                unread.map(|marker| marker.before_message_id) == Some(m.id)
                    || album_group_id(m) != 0
            });
            let mut album_item_rects: Vec<(i64, Rect)> = Vec::new();
            let mut album_caption_rects: Vec<(i64, Rect)> = Vec::new();
            if unit.album {
                album_row(&mut row_ui, &album, prev, opts, selection_gutter);
                album_item_rects = unit_messages
                    .iter()
                    .filter_map(|message| {
                        super::media::take_album_item_rect(ui.ctx(), message.id)
                            .map(|rect| (message.id, rect))
                    })
                    .collect();
                album_caption_rects = unit_messages
                    .iter()
                    .filter_map(|message| {
                        super::media::take_album_caption_rect(ui.ctx(), message.id)
                            .map(|rect| (message.id, rect))
                    })
                    .collect();
            } else {
                // 分组边界要下一行才判得出来：相册 / 单条都按原始消息序列取后继。
                row_with_gutter(
                    &mut row_ui,
                    &messages[unit.start],
                    Neighbors {
                        prev,
                        next,
                        break_before,
                        break_after,
                    },
                    opts,
                    selection_gutter,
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
            if let Some(anim) = motion_follow_bottom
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
            let layout_height = if enter.is_some() {
                height
            } else if above_viewport || below_viewport || !hold_visible {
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
            // 整行命中区用内容 Ui 的完整宽度：虚拟化只画视口附近的行，
            // 用 min_rect 会让命中宽度随滚动位置变化。
            let message_id = messages[unit.start].id;
            if single_selectable {
                // 选择态下非相册消息整行都可点（左键 / 右键 / 触控轻点都切换）；普通态
                // 仍只用 hover sense，不能吞掉正文链接和媒体自身的点击。
                let hit_id = ui.scope_id().with(("message-context", message_id));
                let hit = ui.interact(hit_rect, hit_id, egui::Sense::click());
                let center_y = bubble_abs
                    .map(|rect| rect.center().y - 3.0)
                    .unwrap_or(hit_rect.center().y);
                let center_x = if row_outgoing {
                    rect_right - selection_gutter * 0.5
                } else {
                    draw_left + selection_gutter * 0.5
                };
                paint_selection_check(
                    ui,
                    Rect::from_center_size(pos2(center_x, center_y), egui::Vec2::splat(24.0)),
                    row_selected,
                    hit.hovered(),
                );
                let toggled = hit.clicked()
                    || context_pos(ui, hit_rect, &hit).is_some_and(|pos| {
                        !text_selection::swallows_touch_context(ui.ctx(), message_id, pos)
                    });
                if toggled {
                    if let Some(callback) = on_context.as_deref_mut() {
                        callback(message_id, hit_rect, hit_rect.center());
                    }
                }
            } else if row_selectable && unit.album {
                // 相册逐项多选：每个媒体格 / 竖排卡片都有自己的勾选圆和命中区，
                // 只切换该成员；画完后注册，压在媒体原有点击之上。
                for &(item_id, rect) in &album_item_rects {
                    let selected = selection.is_some_and(|selection| selection.contains(item_id));
                    let hit = ui
                        .interact(
                            rect,
                            ui.scope_id().with(("message-select-item", item_id)),
                            egui::Sense::click(),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    let inset = 18.0_f32.min(rect.width() * 0.5).min(rect.height() * 0.5);
                    let check_center = pos2(rect.right() - inset, rect.top() + inset);
                    paint_selection_check(
                        ui,
                        Rect::from_center_size(check_center, egui::Vec2::splat(24.0)),
                        selected,
                        hit.hovered(),
                    );
                    let toggled = hit.clicked()
                        || context_pos(ui, rect, &hit).is_some_and(|pos| {
                            !text_selection::swallows_touch_context(ui.ctx(), item_id, pos)
                        });
                    if toggled {
                        if let Some(callback) = on_context.as_deref_mut() {
                            callback(item_id, rect, rect.center());
                        }
                    }
                }
                if album_select_all {
                    let center_x = if row_outgoing {
                        rect_right - selection_gutter * 0.5
                    } else {
                        draw_left + selection_gutter * 0.5
                    };
                    let center_y = bubble_abs
                        .map(|rect| rect.bottom() - 20.0)
                        .unwrap_or(hit_rect.bottom() - 20.0);
                    let check_rect =
                        Rect::from_center_size(pos2(center_x, center_y), egui::Vec2::splat(24.0));
                    let hit_rect = check_rect.expand(5.0);
                    let hit = ui
                        .interact(
                            hit_rect,
                            ui.scope_id().with(("message-album-select-all", message_id)),
                            egui::Sense::click(),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    let all_selected = selection.is_some_and(|selection| {
                        unit_messages
                            .iter()
                            .all(|message| selection.contains(message.id))
                    });
                    paint_selection_check(ui, check_rect, all_selected, hit.hovered());
                    let toggled = hit.clicked()
                        || context_pos(ui, hit_rect, &hit).is_some_and(|pos| {
                            !text_selection::swallows_touch_context(ui.ctx(), message_id, pos)
                        });
                    if toggled {
                        if let Some(callback) = on_select_album.as_deref_mut() {
                            let ids: Vec<i64> = unit_messages.iter().map(|m| m.id).collect();
                            callback(&ids);
                        }
                    }
                }
            } else if selection.is_none() {
                if let Some(callback) = on_context.as_deref_mut() {
                    let hit = ui.interact(
                        hit_rect,
                        ui.scope_id().with(("message-context", message_id)),
                        egui::Sense::hover(),
                    );
                    if let Some(pos) = context_pos(ui, hit_rect, &hit) {
                        // 相册按实际右击的说明文字（caption owner）或格子定位 message；
                        // 两者都未命中时才回退到组内首条。触控长按是否让位给文本选择
                        // 也必须用解析后的 id，否则说明文字的正文快照对不上。
                        let context_id = if unit.album {
                            super::media::resolve_album_context_target(
                                message_id,
                                &album_caption_rects,
                                &album_item_rects,
                                pos,
                            )
                        } else {
                            message_id
                        };
                        if !text_selection::swallows_touch_context(ui.ctx(), context_id, pos) {
                            callback(context_id, hit_rect, pos);
                        }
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
                    album_row(&mut ghost_ui, &album, ghost.line.prev.as_ref(), opts, 0.0);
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

    /// 本帧真正落在 `viewport` 里的消息中最大的 id（已读上报用）。
    ///
    /// `message_rects` 里除了视口内的行，还有视口上下各 `BUFFER` 的预绘行、跳转
    /// 定位时上下各一屏的目标行、以及 `full_frames` 兜底时的整段历史：它们都被
    /// 「画」了，但用户根本没看到。已读只能按本函数算，`viewport` 由调用方按输入条
    /// 上沿裁好（见 message_view 的 `message_viewport`）。
    pub fn highest_visible_id(&self, viewport: Rect) -> Option<i64> {
        highest_visible_id_in(&self.message_rects, viewport)
    }

    /// 本帧真正落在 `viewport` 里的最小 / 最大消息 id。
    pub fn visible_bounds(&self, viewport: Rect) -> Option<(i64, i64)> {
        visible_bounds_in(&self.message_rects, viewport)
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
                crate::store::community::revision(),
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
            message.sender_chat.hash(&mut hasher);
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
    visible_bounds_in(rects, viewport).map(|(_, max)| max)
}

fn visible_bounds_in(rects: &[(i64, Rect)], viewport: Rect) -> Option<(i64, i64)> {
    rects
        .iter()
        .filter(|(_, rect)| rect.intersects(viewport))
        .fold(None, |bounds, (id, _)| {
            Some(match bounds {
                Some((min, max)) => (min.min(*id), max.max(*id)),
                None => (*id, *id),
            })
        })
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
    community_revision: u64,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    summary_generation.hash(&mut hasher);
    if messages.iter().any(message_uses_community_name) {
        community_revision.hash(&mut hasher);
    }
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
        message.ephemeral.hash(&mut hasher);
        message.ephemeral_receiver_label.hash(&mut hasher);
        message.channel_post.hash(&mut hasher);
        message.sender_id.hash(&mut hasher);
        message.sender_chat.hash(&mut hasher);
        message.sender.hash(&mut hasher);
        message.via_bot_username.hash(&mut hasher);
        message.guest_bot_caller.hash(&mut hasher);
        message.guest_bot_sender.hash(&mut hasher);
        message.album_id.hash(&mut hasher);
        message.reactions.len().hash(&mut hasher);
        message.contains_unread_mention.hash(&mut hasher);
        message.unread_reactions.len().hash(&mut hasher);
        message.reply_to.is_some().hash(&mut hasher);
        message.forward.is_some().hash(&mut hasher);
        message.inline_keyboard.len().hash(&mut hasher);
    }
    // 未读 @ / 回应提示会改变回应行（可能新增一行），且对应消息不保证落在
    // 抽样步长上：逐条哈希这两项，保证任何位置的提示变化都能触发重排。
    for message in messages {
        message.contains_unread_mention.hash(&mut hasher);
        message.unread_reactions.len().hash(&mut hasher);
        for reaction in &message.unread_reactions {
            reaction.emoji.hash(&mut hasher);
            reaction.custom_emoji_id.hash(&mut hasher);
            reaction.paid.hash(&mut hasher);
            reaction.count.hash(&mut hasher);
        }
    }
    // 相册说明由组内任意成员承载：说明文字 / 归属变化会改整行高度，且正文在
    // `content` 里而不是 `msg.text`（媒体 / 文件预览只是类型占位）。相册成员不能
    // 依赖抽样步长，否则非首条 caption 的编辑会漏掉行高缓存重建。
    for message in messages {
        if album_group_id(message) != 0 {
            message.id.hash(&mut hasher);
            message.content.edit_text().hash(&mut hasher);
            message.edited.hash(&mut hasher);
        }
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
    community_revision: u64,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    if messages[start..end].iter().any(message_uses_community_name) {
        community_revision.hash(&mut hasher);
    }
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
        message.content.edit_text().hash(&mut hasher);
        message.date.hash(&mut hasher);
        message.edited.hash(&mut hasher);
        // 回应行高不只由条数决定：形态（数字 vs 头像行）、是否标签、选中态都会改
        // 药丸宽高与换行行数。只哈希 len() 会让「条数没变但形态变了」的消息沿用旧行高，
        // 表现为回应区被裁掉或底部留白不对。
        message.reactions.len().hash(&mut hasher);
        message.reactions_are_tags.hash(&mut hasher);
        message.contains_unread_mention.hash(&mut hasher);
        message.unread_reactions.len().hash(&mut hasher);
        for reaction in &message.reactions {
            reaction.count.hash(&mut hasher);
            reaction.chosen.hash(&mut hasher);
            reaction.shows_count().hash(&mut hasher);
            reaction.recent_senders.len().hash(&mut hasher);
            reaction.paid.hash(&mut hasher);
            reaction.custom_emoji_id.hash(&mut hasher);
            reaction.emoji.hash(&mut hasher);
        }
        for reaction in &message.unread_reactions {
            reaction.emoji.hash(&mut hasher);
            reaction.custom_emoji_id.hash(&mut hasher);
            reaction.paid.hash(&mut hasher);
            reaction.count.hash(&mut hasher);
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
        message.ephemeral.hash(&mut hasher);
        message.ephemeral_receiver_label.hash(&mut hasher);
        message.sender.hash(&mut hasher);
        message.sender_id.hash(&mut hasher);
        message.sender_chat.hash(&mut hasher);
        message.channel_post.hash(&mut hasher);
        message.via_bot_username.hash(&mut hasher);
        message.guest_bot_caller_id.hash(&mut hasher);
        message.guest_bot_caller.hash(&mut hasher);
        message.guest_bot_sender.hash(&mut hasher);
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

/// 只有带社区名称的服务消息需要跟随社区缓存版本号失效。
fn message_uses_community_name(message: &MessageView) -> bool {
    matches!(
        &message.content,
        MessageContent::Service(service)
            if matches!(
                service.kind.as_str(),
                "messageChatJoinFromCommunity" | "messageChatAddedToCommunity"
            )
    )
}

/// 没量过的高度：按内容类型给个初值。只影响滚动条比例与上方留白，不影响已画出的行。
fn estimate_height(msg: &MessageView, album: bool) -> f32 {
    if album {
        return 300.0;
    }
    let base = match &msg.content {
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
    };
    if msg.ephemeral {
        base + 28.0
    } else {
        base
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::message::{MediaContent, MessageContent, MessageView};

    fn motion_text(id: i64, text: &str) -> MessageView {
        MessageView {
            id,
            date: 1_700_000_000 + id,
            text: text.to_owned(),
            content: MessageContent::Text(crate::store::message::TextContent {
                text: text.to_owned(),
                ..Default::default()
            }),
            ..MessageView::default()
        }
    }

    fn render_motion_frame(
        ctx: &egui::Context,
        window: &mut RowWindow,
        messages: &[MessageView],
        now: f64,
        follow_bottom: bool,
        seek: Option<f32>,
        last_offset: &mut f32,
    ) -> (Vec<(i64, Rect)>, f32) {
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(800.0, 480.0),
        ));
        input.time = Some(now);
        let previous = *last_offset;
        let mut offset = previous;
        let mut output = ctx.run_ui(input, |ui| {
            let shift = window.prepare(
                ui.ctx(),
                1,
                messages,
                RowOpts::default(),
                None,
                false,
                0.0,
                Some(previous),
                true,
                follow_bottom,
            );
            let mut area = egui::ScrollArea::vertical()
                .id_salt("motion-follow-probe")
                .auto_shrink([false, false])
                .max_height(480.0);
            if let Some(seek) = seek {
                area = area.vertical_scroll_offset(seek);
            } else if follow_bottom {
                area = area.stick_to_bottom(true);
            } else if shift.abs() > 0.5 {
                area = area.vertical_scroll_offset((previous + shift).max(0.0));
            }
            let shown = area.show(ui, |ui| {
                window.show(
                    ui,
                    1,
                    messages,
                    RowOpts::default(),
                    None,
                    None,
                    None,
                    false,
                    None,
                    None,
                );
            });
            offset = shown.state.clamped_offset().y;
        });
        output.textures_delta.clear();
        *last_offset = offset;
        (window.message_rects.clone(), offset)
    }

    #[test]
    fn new_tail_message_while_following_bottom_slides_up_then_settles() {
        let ctx = egui::Context::default();
        let mut window = RowWindow::default();
        let mut messages: Vec<MessageView> = (1..=40)
            .map(|id| motion_text(id, &format!("消息 {id} {}", "正文".repeat(id as usize % 5))))
            .collect();
        let mut offset = 0.0;
        for step in 0..6 {
            let _ = render_motion_frame(
                &ctx,
                &mut window,
                &messages,
                step as f64 / 60.0,
                true,
                None,
                &mut offset,
            );
        }
        assert!(window.motion.entering.is_empty());
        for warm in 0..4 {
            let _ = render_motion_frame(
                &ctx,
                &mut window,
                &messages,
                0.9 + warm as f64 / 60.0,
                true,
                None,
                &mut offset,
            );
        }
        let (before, _) =
            render_motion_frame(&ctx, &mut window, &messages, 1.0, true, None, &mut offset);
        let baseline_old_top = before
            .iter()
            .find(|(id, _)| *id == 40)
            .map(|(_, rect)| rect.top())
            .expect("贴底时最后一条旧消息应可见");

        messages.push(motion_text(41, "新到的消息"));
        let mut previous_old_top = baseline_old_top;
        let mut previous_new_top = f32::INFINITY;
        let mut early_new_top = None;
        let mut late_new_top = 0.0;
        for step in 0..20 {
            let now = 1.0 + step as f64 / 60.0;
            let (frame, _) =
                render_motion_frame(&ctx, &mut window, &messages, now, true, None, &mut offset);
            if step == 0 {
                assert_eq!(window.motion.entering.len(), 1, "贴底新消息仍应入场");
                assert_eq!(window.motion.entering[0].key.id, 41);
            }
            let old_top = frame
                .iter()
                .find(|(id, _)| *id == 40)
                .map(|(_, rect)| rect.top())
                .expect("旧消息应持续可见");
            assert!(
                old_top <= previous_old_top + 0.6,
                "旧消息不能向下回跳：{previous_old_top:.1} → {old_top:.1}"
            );
            if step == 0 {
                assert!(
                    (old_top - baseline_old_top).abs() <= 0.6,
                    "到达首帧旧消息不能跳：{baseline_old_top:.1} → {old_top:.1}"
                );
            } else {
                assert!(
                    previous_old_top - old_top <= 8.0,
                    "旧消息上移出现跳帧：{previous_old_top:.1} → {old_top:.1}"
                );
            }
            previous_old_top = old_top;

            let new_top = frame
                .iter()
                .find(|(id, _)| *id == 41)
                .map(|(_, rect)| rect.top())
                .expect("新消息应画出");
            if step == 0 {
                early_new_top = Some(new_top);
            } else {
                assert!(
                    previous_new_top - new_top <= 8.0,
                    "新消息滑入出现跳帧：{previous_new_top:.1} → {new_top:.1}"
                );
            }
            assert!(
                new_top <= previous_new_top + 0.6,
                "新消息不能向下回弹：{previous_new_top:.1} → {new_top:.1}"
            );
            previous_new_top = new_top;
            late_new_top = new_top;
        }
        let early_new_top = early_new_top.expect("首帧应画出新消息");
        assert!(
            early_new_top > late_new_top + 20.0,
            "新消息应从下方滑入：起点 {early_new_top:.1}，终点 {late_new_top:.1}"
        );
        assert!(window.motion.entering.is_empty(), "250ms 后动画应结束");
    }

    #[test]
    fn bottom_arrival_without_scroll_room_does_not_push_existing_rows() {
        let ctx = egui::Context::default();
        let mut window = RowWindow::default();
        let mut messages: Vec<MessageView> = (1..=3)
            .map(|id| motion_text(id, &format!("短消息 {id}")))
            .collect();
        let mut offset = 0.0;
        let mut baseline = Vec::new();
        for step in 0..8 {
            let (rects, _) = render_motion_frame(
                &ctx,
                &mut window,
                &messages,
                step as f64 / 60.0,
                true,
                None,
                &mut offset,
            );
            baseline = rects;
        }
        let baseline_tops: Vec<(i64, f32)> = baseline
            .iter()
            .map(|(id, rect)| (*id, rect.top()))
            .collect();
        messages.push(motion_text(4, "新到的消息"));
        for step in 0..20 {
            let now = 1.0 + step as f64 / 60.0;
            let (frame, _) =
                render_motion_frame(&ctx, &mut window, &messages, now, true, None, &mut offset);
            for (id, baseline_top) in &baseline_tops {
                let top = frame
                    .iter()
                    .find(|(frame_id, _)| frame_id == id)
                    .map(|(_, rect)| rect.top())
                    .unwrap_or(f32::NAN);
                assert!(
                    (top - baseline_top).abs() <= 0.5,
                    "内容不足一屏时旧消息不能移动：{id} {baseline_top:.1} → {top:.1}"
                );
            }
        }
        assert!(
            window.motion.entering.is_empty(),
            "短会话入场状态也应正常收敛"
        );
    }

    #[test]
    fn new_tail_message_while_reading_history_does_not_move_viewport() {
        let ctx = egui::Context::default();
        let mut window = RowWindow::default();
        let mut messages: Vec<MessageView> = (1..=60)
            .map(|id| motion_text(id, &format!("消息 {id} {}", "正文".repeat(id as usize % 7))))
            .collect();
        let mut offset = 0.0f32;
        let _ = render_motion_frame(
            &ctx,
            &mut window,
            &messages,
            0.0,
            false,
            Some(1800.0),
            &mut offset,
        );
        let mut rects = Vec::new();
        for step in 1..=10 {
            let (next, _) = render_motion_frame(
                &ctx,
                &mut window,
                &messages,
                step as f64 / 60.0,
                false,
                None,
                &mut offset,
            );
            rects = next;
        }
        let viewport = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 480.0));
        let (anchor_id, baseline_top) = rects
            .iter()
            .find(|(_, rect)| rect.top() >= viewport.top() && rect.bottom() <= viewport.bottom())
            .map(|(id, rect)| (*id, rect.top()))
            .expect("历史位置应至少完整显示一条消息");
        let baseline_offset = offset;
        assert!(window.motion.entering.is_empty());

        messages.push(motion_text(61, "刚收到的新消息"));
        for (step, now) in [1.0, 1.05, 1.15, 1.30].into_iter().enumerate() {
            let (current, current_offset) =
                render_motion_frame(&ctx, &mut window, &messages, now, false, None, &mut offset);
            let top = current
                .iter()
                .find(|(id, _)| *id == anchor_id)
                .map(|(_, rect)| rect.top())
                .unwrap_or(f32::NAN);
            assert!(
                (top - baseline_top).abs() <= 0.5,
                "第 {} 帧历史阅读位置被新消息推走：{baseline_top:.1} → {top:.1}",
                step
            );
            assert!(
                (current_offset - baseline_offset).abs() <= 0.5,
                "第 {} 帧滚动偏移被新消息改变：{baseline_offset:.1} → {current_offset:.1}",
                step
            );
            assert!(
                window.motion.entering.is_empty(),
                "不在贴底跟随时不得启动新消息入场"
            );
        }
        assert_eq!(
            window.units.last().map(|unit| unit.first_id),
            Some(61),
            "上翻阅读时新消息仍必须进入列表"
        );

        let (scrolled, _) = render_motion_frame(
            &ctx,
            &mut window,
            &messages,
            1.4,
            false,
            Some(baseline_offset),
            &mut offset,
        );
        assert!(
            scrolled.iter().all(|(id, _)| *id != 61),
            "61 不应出现在历史视口"
        );

        let (_, bottom_offset) =
            render_motion_frame(&ctx, &mut window, &messages, 1.4, true, None, &mut offset);
        assert!(
            window.motion.entering.is_empty(),
            "回到贴底时不能重播上翻期间的新消息"
        );
        let (_, settled_offset) =
            render_motion_frame(&ctx, &mut window, &messages, 1.45, true, None, &mut offset);
        assert!(
            (settled_offset - bottom_offset).abs() <= 0.5,
            "贴底跟随新消息不应再推一次：{bottom_offset:.1} → {settled_offset:.1}"
        );
    }

    fn album_media(id: i64, caption: &str) -> MessageView {
        MessageView {
            id,
            // 与真实解析一致：媒体消息的 `text` 是类型占位，正文在 content.caption。
            text: "图片".to_owned(),
            album_id: 7,
            content: MessageContent::Media(MediaContent {
                caption: caption.to_owned(),
                ..MediaContent::default()
            }),
            ..MessageView::default()
        }
    }

    #[test]
    fn cache_fingerprints_track_non_first_album_caption_edit() {
        let before = vec![
            album_media(1, ""),
            album_media(2, "旧说明"),
            album_media(3, ""),
        ];
        let mut after = before.clone();
        if let MessageContent::Media(media) = &mut after[1].content {
            media.caption = "改过以后的更长说明".to_owned();
        }
        // 预览占位 / 编辑态都没变，只有非首条成员的 content.caption 变了。
        assert_eq!(before[1].text, after[1].text);
        assert_eq!(before[1].edited, after[1].edited);

        let opts = RowOpts::default();
        assert_ne!(
            shape_fingerprint(&before, opts, None, 0, 0),
            shape_fingerprint(&after, opts, None, 0, 0)
        );
        assert_ne!(
            unit_signature(
                &before,
                0,
                before.len(),
                true,
                false,
                false,
                opts,
                7,
                &[],
                0
            ),
            unit_signature(&after, 0, after.len(), true, false, false, opts, 7, &[], 0)
        );
    }

    #[test]
    fn cache_fingerprints_track_unread_prompts() {
        let before = vec![MessageView {
            id: 1,
            ..MessageView::default()
        }];
        let mut after = before.clone();
        after[0].contains_unread_mention = true;

        let opts = RowOpts::default();
        assert_ne!(
            shape_fingerprint(&before, opts, None, 0, 0),
            shape_fingerprint(&after, opts, None, 0, 0)
        );
        assert_ne!(
            unit_signature(
                &before,
                0,
                before.len(),
                true,
                false,
                false,
                opts,
                0,
                &[],
                0
            ),
            unit_signature(&after, 0, after.len(), true, false, false, opts, 0, &[], 0)
        );
    }

    #[test]
    fn visible_bounds_include_every_visible_message_id() {
        let rects = vec![
            (1, Rect::from_min_max(pos2(0.0, 0.0), pos2(10.0, 10.0))),
            (2, Rect::from_min_max(pos2(0.0, 12.0), pos2(10.0, 22.0))),
            (3, Rect::from_min_max(pos2(0.0, 24.0), pos2(10.0, 34.0))),
        ];
        let viewport = Rect::from_min_max(pos2(0.0, 11.0), pos2(10.0, 25.0));
        assert_eq!(visible_bounds_in(&rects, viewport), Some((2, 3)));
        assert_eq!(visible_bounds_in(&rects, Rect::NOTHING), None);
    }
}
