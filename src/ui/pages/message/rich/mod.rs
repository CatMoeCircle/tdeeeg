//! 富文本消息（`messageRichMessage`）气泡渲染。
//!
//! 数据模型见 [`crate::store::rich`]；这里只负责把模型排成 egui 控件。
//!
//! 分工：
//! - `inline`：把 [RichText] 树拍平成「词 / 自定义 emoji / 文内按钮 / 公式」的流式排版；
//! - `blocks`：段落、标题、列表、表格、折叠、引用、代码块、按钮行等版式块；
//! - `media`：图片 / 拼贴 / 幻灯片 / 视频 / 音频 / 语音 / 文件 / 地图等媒体块；
//! - 本模块：容器与间距规则、水平内边距、标题栏与状态、容器递归、说明文字。
//!
//! # 版式规则
//!
//! - 左右内边距：媒体 / 表格 / cover / map / chatLink 出血为 0，其余 10pt；
//! - 块间距：首块 0（音频 4）；段落接段落 0；按钮行接按钮行 4；分隔线上下 12/4；
//!   其余 8；根层最后一块（非整幅媒体）额外 6。

pub mod blocks;
pub mod inline;
pub mod media;

use eframe::egui::{self, Ui};

use crate::store::message::{MessageContent, MessageView};
use crate::store::rich::{RichBlock, RichCaption, RichMessage, RichText};

/// 富文本内容列最大宽度。桌面端比普通气泡宽一档（表格 / 拼贴需要空间），
/// 手机端按可用宽度收缩。
pub const RICH_MAX_WIDTH: f32 = 560.0;
/// 非出血块的水平内边距。
pub const PAD_X: f32 = 10.0;
/// 说明文字 / 表格标题相对于气泡边缘的左缩进。
///
/// caption 排在「文章正文带」而不是媒体左边缘（内距 11/8/11/8），
/// 所以出血块的媒体贴边、文字缩进 11pt；否则「定位」「66」「表单」这类说明会顶到气泡边上。
pub const CAPTION_INSET: f32 = 11.0;

/// 绘制富文本消息。非富文本返回 false（内容分派契约见 `ui/message/mod.rs`）。
pub fn draw(ui: &mut Ui, msg: &MessageView) -> bool {
    let MessageContent::Rich(rich) = &msg.content else {
        return false;
    };
    if rich.is_visually_empty() {
        // 空富消息：一行淡色占位，避免出现「没有内容的气泡」。
        ui.label(
            egui::RichText::new(crate::i18n::tr_own("富文本消息"))
                .size(12.0)
                .color(crate::theme::text_muted()),
        );
        return true;
    }
    draw_message(ui, msg, rich);
    true
}

fn draw_message(ui: &mut Ui, msg: &MessageView, rich: &RichMessage) {
    let width = ui.available_width().min(RICH_MAX_WIDTH);
    ui.set_max_width(width);
    // 块之间的垂直间距完全由 [spacing] 决定：egui 默认 item_spacing.y（8pt）会和
    // 显式间距叠加，导致「段落接段落 0pt」这类规则失效、整条消息凭空松一档。
    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
    let ctx = BlockCtx {
        msg,
        rtl: rich.is_rtl,
        depth: 0,
        key: hash_key(msg.id as u64, &[]),
        width,
        bleed: false,
    };
    draw_blocks(ui, &rich.blocks, &ctx, true);
    // 根层最后一个块的下边距。
    if let Some(last) = rich.blocks.last() {
        if !is_bleed(last) {
            ui.add_space(6.0);
        }
    }
}

/// 递归绘制一组块（容器块、列表项内部共用）。
pub fn draw_blocks(ui: &mut Ui, blocks: &[RichBlock], ctx: &BlockCtx, root: bool) {
    let mut previous: Option<&RichBlock> = None;
    for (index, block) in blocks.iter().enumerate() {
        if block.is_visually_empty() {
            continue;
        }
        if let Some(prev) = previous {
            let gap = spacing(prev, block, root);
            if gap > 0.0 {
                ui.add_space(gap);
            }
        }
        let child = BlockCtx {
            key: hash_key(ctx.msg.id as u64, &[ctx.key, index as u64]),
            depth: ctx.depth + 1,
            ..*ctx
        };
        draw_block(ui, block, &child);
        previous = Some(block);
    }
}

/// 单块分派：媒体块交给 `media`，其余交给 `blocks`。
///
/// 这里不用 `ui.horizontal` 做左右内边距：egui 的水平容器会按
/// `spacing.interact_size.y` 给一个最小高度，每个块凭空多出约 10pt，
/// 整条消息凭空松一大截。所以改成「先算内缩矩形 → 在矩形里画 → 按内容高度推光标」，
/// 块的高度就严格等于内容高度。
pub fn draw_block(ui: &mut Ui, block: &RichBlock, ctx: &BlockCtx) {
    if ctx.depth <= 1 {
        // 根级块各画各的：先清掉上一块记下的末行，只有本块自己的最后一行能落状态行。
        crate::ui::pages::message::clear_last_line(ui.ctx(), ctx.msg.id);
    }
    let bleed = is_bleed(block);
    let pad = if bleed { 0.0 } else { PAD_X };
    let inner_width = if bleed {
        ctx.width
    } else {
        (ctx.width - PAD_X * 2.0).max(80.0)
    };
    let inner = BlockCtx {
        width: inner_width,
        bleed,
        ..*ctx
    };
    let rect = ui.available_rect_before_wrap();
    let inset = egui::Rect::from_min_size(
        egui::pos2(rect.left() + pad, rect.top()),
        egui::vec2(inner_width, 0.0),
    );
    let drawn = ui
        .scope_builder(
            egui::UiBuilder::new()
                .max_rect(inset)
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| {
                ui.set_width(inner_width);
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                // 未知 / 不该出现的块不占空间（调用方已经过滤 is_visually_empty）。
                let mounted = media::draw(ui, block, &inner) || blocks::draw(ui, block, &inner);
                (mounted, ui.min_rect().height())
            },
        )
        .inner;
    // 内容高度决定光标推进量；块本身不产生额外垂直留白（间距由 [spacing] 统一给）。
    let height = drawn.1.max(1.0);
    ui.advance_cursor_after_rect(egui::Rect::from_min_size(
        rect.min,
        egui::vec2(ctx.width.max(1.0), height),
    ));
}

/// 说明文字（caption）：媒体块下方，正文 + 来源署名，居中排。
pub fn draw_caption(ui: &mut Ui, caption: &RichCaption, ctx: &BlockCtx) {
    if caption.is_empty() {
        return;
    }
    // 说明文字**不贴媒体边缘**：caption 排在「文章正文带」上（内距 11/8/11/8）。
    // 出血块（图片 / 视频 / 地图 / 拼贴 / 幻灯片 / 表格 / 封套）的**媒体本身**贴边，
    // 但紧随其后的文字要缩进，否则「定位」「66」「表单」这类说明会顶到气泡边上。
    let (left, width) = caption_band(ctx);
    ui.add_space(4.0);
    let rect = ui.available_rect_before_wrap();
    let inset = egui::Rect::from_min_size(
        egui::pos2(rect.left() + left, rect.top()),
        egui::vec2(width, 0.0),
    );
    let used = ui
        .scope_builder(
            egui::UiBuilder::new()
                .max_rect(inset)
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                if !caption.text.is_empty() {
                    let mut opts = inline::TextOpts::caption(width);
                    opts.meta_tail = ctx.depth <= 1;
                    let _ = inline::draw(ui, &caption.text, &opts);
                }
                if !caption.credit.is_empty() {
                    ui.add_space(1.0);
                    let mut opts = inline::TextOpts::caption(width);
                    opts.color = crate::theme::text_muted();
                    opts.size -= 1.0;
                    // 署名是说明文字的最后一行，状态行跟着它落位。
                    opts.meta_tail = ctx.depth <= 1;
                    let _ = inline::draw(ui, &caption.credit, &opts);
                }
                ui.min_rect().height()
            },
        )
        .inner;
    // 整行推进（媒体块是整宽占位的，说明行也要占满整宽，不能把光标缩进）。
    ui.advance_cursor_after_rect(egui::Rect::from_min_size(
        rect.min,
        egui::vec2(rect.width().max(1.0), used.max(1.0)),
    ));
}

/// 说明文字的 `(左缩进, 可用宽度)`。
///
/// 出血块（媒体 / 表格 / 封套）的媒体贴到气泡边，说明文字要让出
/// [`CAPTION_INSET`]；非出血块已经在 [`PAD_X`] 的内边距里，不再二次缩进
/// （否则会有 10 + 11 = 21pt 的深缩进）。
fn caption_band(ctx: &BlockCtx) -> (f32, f32) {
    if ctx.bleed {
        let inset = CAPTION_INSET.min((ctx.width - 80.0).max(0.0) * 0.5);
        (inset, (ctx.width - inset * 2.0).max(80.0))
    } else {
        (0.0, ctx.width)
    }
}

/// 块级富文本（段落 / 标题等）：宽度约束到内容列，返回是否有内容。
pub fn draw_rich_text(ui: &mut Ui, text: &RichText, opts: &inline::TextOpts) -> bool {
    if text.is_empty() {
        return false;
    }
    let _ = inline::draw(ui, text, opts);
    true
}

/// 块间垂直间距。
fn spacing(previous: &RichBlock, next: &RichBlock, root: bool) -> f32 {
    if matches!(next, RichBlock::Divider) {
        return 12.0;
    }
    if matches!(previous, RichBlock::Divider) {
        return 4.0;
    }
    if matches!(previous, RichBlock::ButtonRow { .. })
        && matches!(next, RichBlock::ButtonRow { .. })
    {
        return 4.0;
    }
    if matches!(previous, RichBlock::Paragraph(_)) && matches!(next, RichBlock::Paragraph(_)) {
        return 0.0;
    }
    if matches!(previous, RichBlock::Audio(_)) && root {
        // 音频块本身带上下留白（音频块首块间距就是 4）。
        return 4.0;
    }
    8.0
}

/// 出血块：左右不留内边距。
pub fn is_bleed(block: &RichBlock) -> bool {
    matches!(
        block,
        RichBlock::Photo(_)
            | RichBlock::Video(_)
            | RichBlock::Animation(_)
            | RichBlock::Collage { .. }
            | RichBlock::Slideshow { .. }
            | RichBlock::Map(_)
            | RichBlock::Table(_)
            | RichBlock::Cover(_)
            | RichBlock::ChatLink { .. }
            | RichBlock::Embedded { .. }
            | RichBlock::EmbeddedPost { .. }
    )
}

/// 块的状态 key：`(消息 id, 父 key, 块下标)` 的稳定哈希。
///
/// 折叠块展开 / 幻灯片页码 / 剧透揭示都按它存在 egui 的临时数据里，
/// 因此同一条消息里的多个块互不干扰，也不会和别的消息串味。
pub fn hash_key(message_id: u64, path: &[u64]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    message_id.hash(&mut hasher);
    path.hash(&mut hasher);
    hasher.finish()
}

/// 块渲染上下文。
#[derive(Clone, Copy)]
pub struct BlockCtx<'a> {
    pub msg: &'a MessageView,
    /// 本块的状态 key（见 [hash_key]）。
    pub key: u64,
    /// 嵌套深度（护栏：容器块递归不会超过解析期的深度上限）。
    pub depth: usize,
    /// 整条消息的书写方向。
    pub rtl: bool,
    /// 本块可用的内容宽度（已扣掉内边距）。
    pub width: f32,
    /// 本块是否出血（媒体 / 表格 / 封套：左右内边距为 0，贴到气泡边）。
    ///
    /// 说明文字要靠它决定是否让出 [`CAPTION_INSET`]：出血块的媒体贴边，但
    /// 紧随其后的文字必须缩进到「文章正文带」。
    pub bleed: bool,
}

impl BlockCtx<'_> {
    /// 取本块的一个布尔状态（折叠 / 复选框 / 剧透）。
    pub fn flag(&self, ctx: &egui::Context, name: &str) -> Option<bool> {
        ctx.data(|data| data.get_temp::<bool>(state_id(self.key, name)))
    }

    /// 写本块的一个布尔状态。
    pub fn set_flag(&self, ctx: &egui::Context, name: &str, value: bool) {
        ctx.data_mut(|data| data.insert_temp(state_id(self.key, name), value));
    }

    /// 取本块的一个普通状态（幻灯片页码等）。
    pub fn value<T: Clone + Send + Sync + 'static>(
        &self,
        ctx: &egui::Context,
        name: &str,
    ) -> Option<T> {
        ctx.data(|data| data.get_temp::<T>(state_id(self.key, name)))
    }

    /// 写本块的一个普通状态。
    pub fn set_value<T: Clone + Send + Sync + 'static>(
        &self,
        ctx: &egui::Context,
        name: &str,
        value: T,
    ) {
        ctx.data_mut(|data| data.insert_temp(state_id(self.key, name), value));
    }

    /// 子上下文（第 `index` 个子项）。
    pub fn child(&self, index: usize) -> Self {
        Self {
            key: hash_key(self.msg.id as u64, &[self.key, index as u64]),
            depth: self.depth + 1,
            ..*self
        }
    }
}

fn state_id(key: u64, name: &str) -> egui::Id {
    egui::Id::unique(("rich-block", key, name))
}

/// 把 TDLib 原始 content 里的按钮 JSON 转成 [crate::store::models::InlineKeyboardButton]：
/// `pageBlockButtonRow` / `richTextButton` 共用（由 store 层解析好，UI 不重复实现）。
/// 富文本消息的「部分内容」判断：`is_full == false` 时 App 需要补拉全文。
pub fn needs_full_load(rich: &RichMessage) -> bool {
    !rich.is_full
}

#[cfg(test)]
mod tests {
    //! 说明文字缩进的纯逻辑测试（视觉仍靠截图验收）。

    use super::*;

    fn ctx(bleed: bool, width: f32) -> BlockCtx<'static> {
        // 用一个静态空消息：这里只用到 width / bleed 两个字段。
        static MSG: std::sync::OnceLock<MessageView> = std::sync::OnceLock::new();
        let msg = MSG.get_or_init(MessageView::default);
        BlockCtx {
            msg,
            key: 1,
            depth: 0,
            rtl: false,
            width,
            bleed,
        }
    }

    #[test]
    fn bleed_blocks_inset_their_caption_text() {
        // 出血块（地图 / 拼贴 / 表格）：媒体贴边，文字让出 CAPTION_INSET。
        let (left, width) = caption_band(&ctx(true, 560.0));
        assert!(
            (left - CAPTION_INSET).abs() < 0.01,
            "出血块说明文字应左缩进 {CAPTION_INSET}，实际 {left}"
        );
        assert!(
            (width - (560.0 - CAPTION_INSET * 2.0)).abs() < 0.01,
            "文字宽度应为 560 - 2×{CAPTION_INSET}，实际 {width}"
        );
        // 左右对称：画出来的文字不会贴任何一边。
        assert!(left > 0.0 && left + width < 560.0);
    }

    #[test]
    fn non_bleed_blocks_do_not_double_inset() {
        // 非出血块已经在 PAD_X 的 10pt 内边距里，说明文字不应再缩进一次。
        let (left, width) = caption_band(&ctx(false, 540.0));
        assert_eq!(left, 0.0);
        assert_eq!(width, 540.0);
    }

    #[test]
    fn caption_inset_shrinks_safely_on_narrow_widths() {
        // 极窄宽度不能算出负数缩进 / 0 宽文字。
        let (left, width) = caption_band(&ctx(true, 60.0));
        assert!(left >= 0.0, "缩进不能为负：{left}");
        assert!(width >= 80.0, "文字宽度有下限：{width}");
        // 正常窄宽（320）仍然保持对称缩进。
        let (left, width) = caption_band(&ctx(true, 320.0));
        assert!((left - CAPTION_INSET).abs() < 0.01);
        assert!(left * 2.0 + width <= 320.0 + 0.01);
    }

    #[test]
    fn caption_inset_matches_official_msg_padding() {
        // msgPadding 左右都是 11px。
        assert_eq!(CAPTION_INSET, 11.0);
    }
}
