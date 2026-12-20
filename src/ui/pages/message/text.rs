//! 文本消息（messageText）：正文（含 TDLib 富文本实体）+ 链接预览卡。
//!
//! 正文 14px / line-height 1.4 / pre-wrap；实体渲染；预览卡按 `show_above_text` 决定上下位置。
//! 链接预览卡：左侧主题色条 + 站点 / 标题 / 描述 + 底部「查看」。
//!
//! 契约见 ui/message/mod.rs 模块文档：命中 MessageContent::Text 时绘制并返回 true；
//! 不负责的变体什么都不画、不占空间，返回 false。
//!
//! # 实体（TDLib formattedText.entities）
//!
//! offset / length 是 UTF-16 code unit 计数（emoji 等代理对占 2 个 unit），
//! 这里先建 utf16 → char → byte 的映射再切片，绝不按字节 / char 下标直接切。
//! 实体可以嵌套与重叠：先给每个字符算出「样式集合」，排版时把连续同样式的字符合并成一个
//! section，按外到内的叠加结果生成 TextFormat。
//! 有 entities 时以实体为准（不再做 URL 扫描）；没有 entities 时退回第一轮的手写 URL / 邮箱扫描。
//!
//! # egui 0.37 的能力边界（降级说明）
//!
//! - 斜体：TextFormat::italics 由 epaint 用字形倾斜实现，可用（未降级）；
//! - 下划线 / 删除线：TextFormat::{underline, strikethrough} 可用（未降级）；
//! - 加粗：默认字体族没有 bold 字重，降级为「浅色加深 / 深色提亮」的强调色；
//! - 代码 / 预格式化：没有独立代码块容器，降级为等宽字体 + 淡底的内联段；
//! - 引用块：按段落近似，整段加左侧品牌色竖条 + 6pt 内缩（不折叠、没有展开按钮）；
//! - 自定义 emoji 原样显示；数学公式只用等宽字体（不做公式排版）。

use eframe::egui::{self, FontId, RichText, Stroke, Ui};

use super::BUBBLE_MAX;
use crate::store::message::{
    LinkPreview, LinkPreviewMediaKind, MessageContent, MessageView, TextContent, TextEntity,
};
use crate::theme;
use crate::ui::components::icons::{self, Icon};

/// 正文字号（--msg-font-size 默认 14px）。
const TEXT_SIZE: f32 = 14.0;
/// 正文行高（line-height: 1.4 → 19.6px）。
const LINE_HEIGHT: f32 = TEXT_SIZE * 1.4;
/// 等宽段字号（代码 text-[13px]）。
const MONO_SIZE: f32 = 13.0;
/// 预览卡描述最多 8 行（-webkit-line-clamp: 8）。
const PREVIEW_DESC_ROWS: usize = 8;
/// 预览卡左右内边距（px-2.5）。
const CARD_PAD_X: f32 = 10.0;
/// 预览卡顶部内边距（pt-2.5）。
const CARD_PAD_TOP: f32 = 10.0;
/// 预览卡底部「查看」按钮区高度（py-2 + 20px 行高）。
const CARD_BUTTON_H: f32 = 36.0;
/// 预览卡色条宽度（w-0.5）。
const ACCENT_BAR_W: f32 = 2.0;
/// 色条与内容的间距（gap-2）。
const ACCENT_GAP: f32 = 8.0;
/// 预览卡的参考宽度（小图卡片的舒适宽度）：正文再短，卡片也撑到这个宽度。
const CARD_PREF_W: f32 = 340.0;
/// 小图模式右侧缩略图边长。
const PREVIEW_THUMB: f32 = 64.0;
/// 预览卡图文间距。
const PREVIEW_GAP: f32 = 8.0;
/// 预览媒体圆角。
const PREVIEW_MEDIA_RADIUS: u8 = 8;
/// 大图高度上限：卡片内容宽 ~310pt，再高就把整条消息挤满一屏。
const PREVIEW_MEDIA_MAX_H: f32 = 320.0;
/// 大图高度下限：极端比例也不塌成一条线。
const PREVIEW_MEDIA_MIN_H: f32 = 72.0;
/// 引用块左侧竖条宽度（border-l-2）。
const QUOTE_BAR_W: f32 = 2.5;
/// 引用块竖条与正文的间距（pl-2）。
const QUOTE_GAP: f32 = 6.0;
/// 引用容器的圆角（6pt）。
const QUOTE_RADIUS: u8 = 6;
/// 引用容器右上角引号的边长。
const QUOTE_GLYPH: f32 = 16.0;
/// 引号距容器右上角的内距。
const QUOTE_GLYPH_MARGIN: f32 = 4.0;
/// 可折叠引用折叠后显示的行数（÷ 20px 行高 = 4 行）。
const QUOTE_COLLAPSED_LINES: f32 = 4.0;
/// 折叠时底部渐隐带的高度（70%→100% 渐变段）。
const QUOTE_FADE_H: f32 = 24.0;
/// 展开 / 收起按钮的点击区边长。
const QUOTE_TOGGLE: f32 = 16.0;

/// 正文最后一行在屏幕坐标里的收尾位置（观看量 / 时间内联用）。
#[derive(Clone, Copy, Debug)]
pub(super) struct TextTail {
    /// 行尾（最后一个字的右边缘）。
    pub(super) end_x: f32,
    /// 该行的垂直中线。
    pub(super) center_y: f32,
}

/// 绘制文本消息正文（含链接预览卡）。非文本类型直接返回 false。
pub fn draw(ui: &mut Ui, msg: &MessageView) -> bool {
    draw_impl(ui, msg, true)
}

/// 原位替换译文：正文不是原消息，不能被选中后带去「引用」。
pub fn draw_translated(ui: &mut Ui, msg: &MessageView) -> bool {
    draw_impl(ui, msg, false)
}

fn draw_impl(ui: &mut Ui, msg: &MessageView, selectable: bool) -> bool {
    let MessageContent::Text(original) = &msg.content else {
        return false;
    };
    // AI 摘要生效时原位替换正文（摘要头在上方单独画，见 `content_column`）；
    // 点摘要头 / 摘要按钮切回原文。
    let summary_content = super::summary::active_content(ui.ctx(), msg.id);
    let content: &TextContent = summary_content.as_ref().unwrap_or(original);
    // 摘要 / 译文都不是原消息正文，选中后不能拿去引用。
    let selectable = selectable && summary_content.is_none();

    let has_text = !content.text.trim().is_empty();
    // 三个字段全空的预览视为数据缺失，不画空卡片。
    let preview = original
        .preview
        .as_ref()
        .filter(|preview| !is_empty_preview(preview));

    // 先量宽再排版：短消息不能被气泡撑满（日志模式给的 Ui 是限宽 460 的）。
    let available = content_width(ui);
    let natural = if has_text {
        natural_text_width(ui, content)
    } else {
        0.0
    };
    let card_pref = if preview.is_some() { CARD_PREF_W } else { 0.0 };
    // 有预览卡时按卡片宽度取 max，保证正文与卡片左右对齐。
    let target = natural.max(card_pref).min(available).max(1.0);

    // show_above_text 的卡片在正文之上，其余在正文之下。
    let mut tail = None;
    if let Some(preview) = preview.filter(|preview| preview.above_text) {
        link_preview(ui, msg.id, preview, target);
    }

    if has_text {
        tail = text_body(ui, content, target, msg.id, selectable);
    } else if preview.is_none() {
        // 数据缺失（TDLib / mock 的 text 为空）时给可见占位，不留一行空白。
        ui.label(
            RichText::new(crate::i18n::tr_own("（空消息）"))
                .size(super::text_body_size(ui))
                .color(theme::text_faint()),
        );
    }

    if let Some(preview) = preview.filter(|preview| !preview.above_text) {
        link_preview(ui, msg.id, preview, target);
        // 预览卡在正文下方：气泡最后一行是卡片，状态行不能贴到正文末行。
        tail = None;
    }

    // 记下正文最后一行，交给状态行判断「内联在行尾」还是「另起一行」。
    if let Some(tail) = tail {
        let left = ui.min_rect().left();
        super::note_last_line(
            ui.ctx(),
            msg.id,
            super::LastLine {
                end_x: tail.end_x,
                center_y: tail.center_y,
                right: left + available,
            },
        );
    }
    true
}

/// 正文：先归一化排版方向，再按有无实体选路径。
///
/// width 是量宽阶段算出的目标宽度（自然宽度 / 卡片宽度 / 可用宽度封顶后的值），
/// 用它固定子 ui 宽度，避免外层限宽 460 的 Ui 把短消息撑成整条。
pub(super) fn text_body(
    ui: &mut Ui,
    content: &TextContent,
    width: f32,
    msg_id: i64,
    selectable: bool,
) -> Option<TextTail> {
    // 外层气泡在「自己发的消息」里是 right_to_left 布局；逐段绘制时会整段右对齐，
    // 这里统一放进 top_down(Align::Min) 的子 ui，保证每段都从左侧起排。
    ui.allocate_ui_with_layout(
        egui::vec2(width, 0.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            // 行距完全交给 line_height，关掉控件间距，避免每段之间多出默认 3pt。
            ui.spacing_mut().item_spacing.y = 0.0;
            if content.entities.is_empty() {
                scan_body(ui, &content.text, width, msg_id, selectable)
            } else {
                entity_body(ui, content, width, msg_id, selectable)
            }
        },
    )
    .inner
}

/// 量出正文不换行时的自然宽度（多段落 / 引用块内缩取最大值）。
fn natural_text_width(ui: &Ui, content: &TextContent) -> f32 {
    if content.entities.is_empty() {
        return ui
            .painter()
            .layout_job(scan_job(
                &content.text,
                f32::INFINITY,
                super::text_body_size(ui),
            ))
            .size()
            .x;
    }
    let text = content.text.as_str();
    let map = TextMap::new(text);
    let styles = styles_for(&content.entities, &map, map.char_count());
    let quotes = quote_ranges(&content.entities, &map);
    let mut width: f32 = 0.0;
    for block in layout_blocks(text, &quotes, &[]) {
        let quoted = block.quote.is_some();
        let (job, _, _) = paragraph_job(
            text,
            &map,
            &styles,
            &[],
            block.lo,
            block.hi,
            f32::INFINITY,
            quoted,
            false,
            super::text_body_size(ui),
        );
        let indent = if quoted { QUOTE_BAR_W + QUOTE_GAP } else { 0.0 };
        width = width.max(ui.painter().layout_job(job).size().x + indent);
    }
    width
}

/// 正文可用宽度：外层气泡已 set_max_width(BUBBLE_MAX)，这里再兜一层。
fn content_width(ui: &Ui) -> f32 {
    ui.available_width().min(BUBBLE_MAX).max(1.0)
}

// ── 无实体回退：手写 URL / 邮箱扫描（第一轮行为）──────────────────────────

/// 没有实体的纯文本：整段排版 + 手写扫描出的链接用主题色高亮。
fn scan_body(
    ui: &mut Ui,
    text: &str,
    width: f32,
    msg_id: i64,
    selectable: bool,
) -> Option<TextTail> {
    let job = scan_job(text, width, super::text_body_size(ui));
    let galley = ui.painter().layout_job(job);
    if galley.size().x <= 0.0 || galley.size().y <= 0.0 {
        return None;
    }
    let (rect, _) = ui.allocate_exact_size(galley.size(), egui::Sense::hover());
    ui.painter()
        .galley(rect.min, galley.clone(), theme::text_primary());
    if selectable {
        let segment = super::text_selection::Segment {
            origin: rect.min,
            rect,
            galley: galley.clone(),
            char_base: 0,
            char_len: text.chars().count(),
        };
        super::text_selection::body(ui, msg_id, text, std::slice::from_ref(&segment), rect);
    }
    row_tail(&galley, rect.min)
}

/// 回退路径的排版：按扫描到的链接切成若干 section（普通文字 / 链接）。
fn scan_job(text: &str, max_w: f32, size: f32) -> egui::text::LayoutJob {
    let plain = egui::TextFormat {
        font_id: FontId::proportional(size),
        color: theme::text_primary(),
        line_height: Some(size * 1.4),
        ..Default::default()
    };
    // 回退路径的链接只换颜色，不画下划线（对齐实体路径；颜色保持原 accent 色）。
    let link = egui::TextFormat {
        color: theme::brand(),
        ..plain.clone()
    };

    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = max_w.max(1.0);

    let mut cursor = 0usize;
    for span in scan_links(text) {
        // scan_links 的区间都落在 char 边界上，直接切片安全。
        if span.start > cursor {
            job.append(&text[cursor..span.start], 0.0, plain.clone());
        }
        job.append(&text[span.start..span.end], 0.0, link.clone());
        cursor = span.end;
    }
    if cursor < text.len() {
        job.append(&text[cursor..], 0.0, plain);
    }
    job
}

/// 有实体时的正文：按段落绘制，引用块段落加左侧竖条并内缩。
fn entity_body(
    ui: &mut Ui,
    content: &TextContent,
    width: f32,
    msg_id: i64,
    selectable: bool,
) -> Option<TextTail> {
    let text = content.text.as_str();
    let map = TextMap::new(text);
    let styles = styles_for(&content.entities, &map, map.char_count());
    let quotes = quote_ranges(&content.entities, &map);
    let expandable_quotes = expandable_quote_ranges(&content.entities, &map);
    let custom_emojis = custom_emoji_spans(&content.entities, &map);
    let targets = link_targets(&content.entities, &map, text);
    // 剧透按消息揭示一次，整条消息的遮挡一起向外扩散消失（RevealSpoilers 的行为）。
    // 揭示状态存在会话级表里，只在重新进入对话时复位；滚动 / 重建不会让遮罩回来。
    let spoiler_id = egui::Id::unique(("msg-text-spoiler", msg_id));
    let spoiler_now = ui.input(|input| input.time);
    let spoiler_phase =
        crate::ui::components::spoiler::reveal_phase(ui.ctx(), spoiler_id, spoiler_now);
    let revealed = matches!(
        spoiler_phase,
        crate::ui::components::spoiler::RevealPhase::Revealed
    );
    let revealing = matches!(
        spoiler_phase,
        crate::ui::components::spoiler::RevealPhase::Revealing(_)
    );
    // 先把所有段落量好（不分配空间），再按「连续引用段落合并成一个容器」绘制：
    // 一个引用块只有**一个**淡底 + 一条竖条 + 右上角一个引号，
    // 逐段各画一套会得到若干个圆角小方块和一堆引号。
    let mut paragraphs = Vec::new();
    for block in layout_blocks(text, &quotes, &expandable_quotes) {
        let (lo, hi) = (block.lo, block.hi);
        let quoted = block.quote.is_some();
        // 引用段落要左右各让出竖条和右上角引号的位置：右侧让不够，字形就会压在
        // 文字上（否则引号会与正文重叠）。
        let reserved = if quoted {
            QUOTE_BAR_W + QUOTE_GAP + QUOTE_GLYPH + QUOTE_GLYPH_MARGIN
        } else {
            0.0
        };
        let available = (width - reserved).max(1.0);
        let (job, links, spoilers) = paragraph_job(
            text,
            &map,
            &styles,
            &targets,
            lo,
            hi,
            available,
            quoted,
            revealed,
            super::text_body_size(ui),
        );
        // 揭示动画期间：底图保持「原文透明」的隐藏排版；另排一份可见正文，
        // 只画在中央扩散的洞口内（洞口外仍是粒子遮罩，清晰原文不会提前漏出）。
        let reveal_galley = if revealing {
            let (visible_job, _, _) = paragraph_job(
                text,
                &map,
                &styles,
                &targets,
                lo,
                hi,
                available,
                quoted,
                true,
                super::text_body_size(ui),
            );
            Some(ui.painter().layout_job(visible_job))
        } else {
            None
        };
        paragraphs.push(LayoutParagraph {
            galley: ui.painter().layout_job(job),
            reveal_galley,
            links,
            spoilers,
            quote: block.quote,
            expandable: block.expandable,
            char_base: lo,
            char_end: hi,
        });
    }
    // 引用块的消息 id：展开态按消息 + 引用块序号存，不影响别的消息。
    let quote_state = egui::Id::unique(("msg-quote-open", msg_id));
    let mut segments = Vec::new();
    let tail = paint_paragraphs(
        ui,
        &paragraphs,
        &custom_emojis,
        spoiler_id,
        spoiler_phase,
        quote_state,
        &mut segments,
    );
    let body_rect = segments.iter().fold(egui::Rect::NOTHING, |rect, segment| {
        rect.union(segment.rect)
    });
    if selectable {
        super::text_selection::body(ui, msg_id, text, &segments, body_rect);
    }
    tail
}

/// 已量好的一个段落（尚未分配空间）。
struct LayoutParagraph {
    galley: std::sync::Arc<egui::Galley>,
    /// 揭示动画期间的可见正文（spoiler 不再透明），按中央洞口裁切绘制。
    reveal_galley: Option<std::sync::Arc<egui::Galley>>,
    links: Vec<EntityLink>,
    spoilers: Vec<(usize, usize)>,
    /// 所属引用实体（`quote_ranges` 下标）；None = 普通段落。
    ///
    /// 同一个引用实体被换行 / 实体边界切出的多段共用这个下标，绘制时合并为
    /// 一个容器；不同引用实体即使相邻也不会被误并成一个框。
    quote: Option<usize>,
    /// 本段在**可折叠**引用里（`…ExpandableBlockQuote`）：折叠时只显示前 4 行。
    expandable: bool,
    /// 本段首字在整条消息里的 char 下标（链接 / emoji 的区间基准）。
    char_base: usize,
    /// 本段结束 char（不含换行符），用于文本选择切片。
    char_end: usize,
}

impl LayoutParagraph {
    /// 本段应占的高度：空段落也保留一个行高，维持 pre-wrap 的空行语义。
    fn height(&self) -> f32 {
        self.galley.size().y.max(LINE_HEIGHT)
    }

    fn is_empty(&self) -> bool {
        self.galley.size().x <= 0.0 && self.galley.size().y <= 0.0
    }
}

/// 逐段绘制；连续引用段落合并进同一个「淡底 + 竖条 + 右上角引号」容器。
///
/// 引用容器规格：
/// - 底色 [`theme::quote_fill`]、竖条 / 引号 [`theme::quote_bar`]、正文 [`theme::quote_text`]；
/// - 竖条 3pt 贴在容器最左，占满容器高度，左侧两角跟随圆角；
/// - 右上角一个 16pt 引号字形
/// - 正文相对容器左缩进 `QUOTE_BAR_W + QUOTE_GAP`。
fn paint_paragraphs(
    ui: &mut Ui,
    paragraphs: &[LayoutParagraph],
    custom_emojis: &[(usize, usize, i64)],
    spoiler_id: egui::Id,
    spoiler_phase: crate::ui::components::spoiler::RevealPhase,
    quote_state: egui::Id,
    segments: &mut Vec<super::text_selection::Segment>,
) -> Option<TextTail> {
    let mut tail = None;
    let mut index = 0usize;
    let mut quote_index = 0usize;
    while index < paragraphs.len() {
        let paragraph = &paragraphs[index];
        if paragraph.quote.is_none() {
            let (rect, paragraph_tail) = paint_one_paragraph(
                ui,
                paragraph,
                paragraph.galley.size().x,
                custom_emojis,
                spoiler_id,
                spoiler_phase,
            );
            tail = paragraph_tail;
            if !paragraph.is_empty() {
                segments.push(super::text_selection::Segment {
                    origin: rect.min,
                    rect,
                    galley: paragraph.galley.clone(),
                    char_base: paragraph.char_base,
                    char_len: paragraph.char_end.saturating_sub(paragraph.char_base),
                });
            }
            index += 1;
            continue;
        }
        // 收集同一个引用实体的连续块（跨换行仍共用容器；相邻的另一个引用实体不并）。
        let quote_id = paragraph.quote;
        let start = index;
        let mut end = index;
        while end < paragraphs.len() && paragraphs[end].quote == quote_id {
            end += 1;
        }
        let run = &paragraphs[start..end];
        // 引用块自带底色 / 内边距，是一块独立的视觉容器：状态行不能贴到引用
        // 正文的末行里（那会压进卡片右下角）。同时必须清掉引用前普通段落的
        // 末行记录，否则折叠引用会把时间定位到上一段、甚至跑到引用上方。
        tail = None;
        let expandable = run.iter().any(|item| item.expandable);
        // 可折叠引用：默认只露前 4 行（maxHeight: 5rem），点箭头展开。
        let open_id = quote_state.with(quote_index);
        let open = ui
            .ctx()
            .data(|data| data.get_temp::<bool>(open_id))
            .unwrap_or(false);
        quote_index += 1;
        let text_w = run
            .iter()
            .map(|item| item.galley.size().x)
            .fold(0.0f32, f32::max);
        let full_height: f32 = run.iter().map(LayoutParagraph::height).sum();
        let line_height = super::text_body_size(ui) * 1.4;
        let collapsed_height = (QUOTE_COLLAPSED_LINES * line_height).min(full_height);
        // 「本来就能折叠」只看内容高度：1~2 行的短引用撑不满折叠高度，
        // 折叠前后一模一样，所以不该有箭头、不该有点击区，也不该画渐隐。
        let collapsible = quote_shows_toggle(expandable, full_height, collapsed_height);
        let clipped = collapsible && !open;
        let height = if clipped {
            collapsed_height
        } else {
            full_height
        };
        let indent = QUOTE_BAR_W + QUOTE_GAP;
        // 右侧留出引号宽度：容器比文字宽 `QUOTE_GLYPH + MARGIN`，字形才不会压字。
        let width = indent + text_w + QUOTE_GLYPH + QUOTE_GLYPH_MARGIN;
        // 只有真的能折叠时才可点：否则整块只是一个静态引用容器（点下去没有任何变化）。
        let sense = if collapsible {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        };
        let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), sense);
        paint_quote_shell(ui, rect);
        // 折叠时把内容裁进容器：超出的行不画，底部叠一条向底色透明的渐隐带。
        let content_rect = egui::Rect::from_min_size(rect.min, egui::vec2(width, height));
        {
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(content_rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            // 必须和父级裁剪求交：set_clip_rect 是「替换」而不是「收缩」，只传自己的
            // 矩形会把消息滚动区的裁剪整个顶掉——引用框里的段落用 painter().galley()
            // 按绝对坐标画，于是能越过滚动区画到页头带上面（引用框文字盖在顶部栏上）。
            child.set_clip_rect(content_rect.intersect(ui.clip_rect()));
            let mut y = rect.min.y;
            for item in run {
                let origin = egui::pos2(rect.min.x + indent, y);
                paint_paragraph_at(
                    &child,
                    item,
                    origin,
                    custom_emojis,
                    spoiler_id,
                    spoiler_phase,
                );
                let paragraph_rect = egui::Rect::from_min_size(
                    origin,
                    egui::vec2(item.galley.size().x, item.height()),
                )
                .intersect(content_rect);
                if !item.is_empty() && paragraph_rect.height() > 0.0 {
                    segments.push(super::text_selection::Segment {
                        origin,
                        rect: paragraph_rect,
                        galley: item.galley.clone(),
                        char_base: item.char_base,
                        char_len: item.char_end.saturating_sub(item.char_base),
                    });
                }
                y += item.height();
            }
        }
        if clipped {
            paint_quote_fade(ui, rect);
        }
        if collapsible {
            paint_quote_toggle(ui, rect, open, response.hovered());
            if response.clicked() {
                // 折叠态只存在本帧的临时数据里（按消息 + 引用块序号），不写进 store。
                ui.ctx().data_mut(|data| data.insert_temp(open_id, !open));
            }
        }
        index = end;
    }
    tail
}

/// 引用内容是否超过折叠高度（「本来就能折叠」的唯一判定）。
///
/// 阈值是 [`QUOTE_COLLAPSED_LINES`] 行：内容不超过它时，折叠前后完全一样，
/// 于是不该出现折叠标 / 折叠交互（用户验收：「折叠后都没有任何变化的情况
/// 也就没有必要显示这个折叠标了」）。单测见 `short_quote_has_no_toggle`。
fn quote_collapses(full_height: f32, collapsed_height: f32) -> bool {
    full_height > collapsed_height + 0.5
}

/// 是否画折叠标（箭头）：只看「本来就能折叠」，**与当前展开态无关**——
/// 展开后仍要能收起，箭头保留（方向由 `open` 反转）。
fn quote_shows_toggle(expandable: bool, full_height: f32, collapsed_height: f32) -> bool {
    expandable && quote_collapses(full_height, collapsed_height)
}

/// 折叠引用的底部渐隐带（70%→100% 透明）。
///
/// egui 没有遮罩蒙版，这里用若干条水平细带叠出来：每条按透视位置混向容器底色，
/// 条数取 12 足够平顺，也不会多出明显可见的分层。
fn paint_quote_fade(ui: &Ui, rect: egui::Rect) {
    const STEPS: usize = 12;
    let fade_h = QUOTE_FADE_H.min(rect.height());
    let top = rect.bottom() - fade_h;
    let fill = theme::quote_fill();
    let step_h = fade_h / STEPS as f32;
    for step in 0..STEPS {
        let t = (step + 1) as f32 / STEPS as f32;
        // 越靠底部越接近完全遮住（alpha 从 0 递增到 1）。
        let alpha = (t * t * 255.0) as u8;
        let band = egui::Rect::from_min_size(
            egui::pos2(rect.left(), top + step as f32 * step_h),
            egui::vec2(rect.width(), step_h.ceil() + 0.5),
        );
        ui.painter().rect_filled(
            band,
            egui::CornerRadius::ZERO,
            egui::Color32::from_rgba_unmultiplied(fill.r(), fill.g(), fill.b(), alpha),
        );
    }
}

/// 可折叠引用右下角的展开 / 收起箭头（16×16，展开时旋转 180°）。
///
/// **没有悬停底色**：这个箭头只有手型光标 +
/// 图标颜色变深，不铺一块 `theme::hover_bg()` 的圆角矩形。这条是刻意为之，
/// 别按 V6 的「圆角 hover」把它加回来——V6 管的是**列表行 / tab 行**那种
fn paint_quote_toggle(ui: &Ui, rect: egui::Rect, open: bool, hovered: bool) {
    let button = egui::Rect::from_min_size(
        egui::pos2(
            rect.right() - QUOTE_GLYPH_MARGIN - QUOTE_TOGGLE,
            rect.bottom() - QUOTE_GLYPH_MARGIN - QUOTE_TOGGLE,
        ),
        egui::vec2(QUOTE_TOGGLE, QUOTE_TOGGLE),
    );
    // 箭头：折叠时朝下（提示「可展开」），展开后旋转 180° 朝上。
    // 图标表里没有 ChevronUp，旋转同一个 ChevronDown。
    let radians = if open { std::f32::consts::PI } else { 0.0 };
    let color = if hovered {
        theme::link()
    } else {
        theme::text_faint()
    };
    if hovered {
        // 只有光标形状 + 颜色变化，不画底（用户的验收要求）。
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    icons::paint_rotated(ui, Icon::ChevronDown, button, color, radians);
}

/// 引用容器的底色 + 左侧竖条 + 右上角引号。
fn paint_quote_shell(ui: &Ui, rect: egui::Rect) {
    let radius = egui::CornerRadius::same(QUOTE_RADIUS);
    ui.painter().rect_filled(rect, radius, theme::quote_fill());
    // 竖条：只圆左侧两角，和容器圆角贴着，不露出一截直角。
    let bar = egui::Rect::from_min_size(rect.min, egui::vec2(QUOTE_BAR_W, rect.height()));
    ui.painter().rect_filled(
        bar,
        egui::CornerRadius {
            nw: QUOTE_RADIUS,
            sw: QUOTE_RADIUS,
            ne: 0,
            se: 0,
        },
        theme::quote_bar(),
    );
    // 右上角引号：`Margin=4`、右对齐。
    let glyph = egui::Rect::from_min_size(
        egui::pos2(
            rect.right() - QUOTE_GLYPH_MARGIN - QUOTE_GLYPH,
            rect.top() + QUOTE_GLYPH_MARGIN,
        ),
        egui::vec2(QUOTE_GLYPH, QUOTE_GLYPH),
    );
    crate::ui::components::tgico::paint_symbol(
        ui,
        crate::ui::components::tgico::Symbol::QuoteClose,
        glyph,
        theme::quote_bar(),
    );
}

/// 最后一行收尾位置：galley 原点在 origin，换算成屏幕坐标。
fn row_tail(galley: &egui::Galley, origin: egui::Pos2) -> Option<TextTail> {
    let last = galley.rows.last()?;
    let row = last.rect();
    Some(TextTail {
        end_x: origin.x + row.right(),
        center_y: origin.y + row.center().y,
    })
}

/// custom emoji 实体的 char 区间（绝对 char 下标）与 id；只收有效 id。
fn custom_emoji_spans(entities: &[TextEntity], map: &TextMap) -> Vec<(usize, usize, i64)> {
    entities
        .iter()
        .filter(|entity| entity.kind == "textEntityTypeCustomEmoji")
        .filter_map(|entity| {
            let id = entity.custom_emoji_id.filter(|id| *id > 0)?;
            let (lo, hi) = map.char_range(entity.offset, entity.length)?;
            (lo < hi).then_some((lo, hi, id))
        })
        .collect()
}

// ── 实体路径：UTF-16 换算 + 样式叠加 + 段落 / 引用块排版 ──────────────────

/// 单个字符叠加后的样式集合（实体可嵌套 / 重叠，取并集）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Style {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    /// 等宽字体（Code / Pre / PreCode / Math）
    mono: bool,
    /// 行内代码（Code / Pre / PreCode）：加粗等宽、无底色、点击复制原文。
    ///
    /// `TextEntityTypeCode` 只用
    /// `Monospace` + `CodeForeground`，**不铺底色**，并包成「点击复制」的超链接
    code: bool,
    /// 剧透：不显示原文，用实心方块遮挡
    spoiler: bool,
    /// 主题色文字（链接 / 提及 / 话题标签 / 命令）
    brand: bool,
    /// 可点击（下划线 + 手型光标）
    link: bool,
    /// 引用块段落（段落级渲染，逐段判断）
    quote: bool,
    /// 保留原字符排版尺寸，但不绘制 custom emoji 的 Unicode 替代字形。
    custom_emoji: bool,
}

impl Style {
    /// 外到内叠加：各项独立，取并集。
    fn merge(&mut self, other: Self) {
        self.bold |= other.bold;
        self.italic |= other.italic;
        self.underline |= other.underline;
        self.strike |= other.strike;
        self.mono |= other.mono;
        self.code |= other.code;
        self.spoiler |= other.spoiler;
        self.brand |= other.brand;
        self.link |= other.link;
        self.quote |= other.quote;
        self.custom_emoji |= other.custom_emoji;
    }
}

/// UTF-16 code unit / char / byte 三种下标的换算表。
///
/// TDLib 实体的 offset / length 以 UTF-16 code unit 计：
/// emoji 这类代理对占 2 个 unit 但只是 1 个 char，必须建表换算后再切片。
struct TextMap {
    /// UTF-16 unit 下标 → char 下标（代理对的两个 unit 都指向同一个 char）
    unit_to_char: Vec<usize>,
    /// char 下标 → 字节偏移（末尾多一个 text.len() 哨兵）
    char_to_byte: Vec<usize>,
}

impl TextMap {
    fn new(text: &str) -> Self {
        let mut unit_to_char = Vec::with_capacity(text.len() + 1);
        let mut char_to_byte = Vec::with_capacity(text.chars().count() + 1);
        for (char_idx, (byte_idx, ch)) in text.char_indices().enumerate() {
            char_to_byte.push(byte_idx);
            for _ in 0..ch.len_utf16() {
                unit_to_char.push(char_idx);
            }
        }
        char_to_byte.push(text.len());
        // 末尾哨兵：offset == 总 unit 数 时映射到文本结尾
        unit_to_char.push(char_to_byte.len().saturating_sub(1));
        Self {
            unit_to_char,
            char_to_byte,
        }
    }

    fn char_count(&self) -> usize {
        self.char_to_byte.len().saturating_sub(1)
    }

    /// char 下标 → 字节偏移（越界时夹到文本结尾，绝不 panic）。
    fn byte(&self, char_idx: usize) -> usize {
        match self.char_to_byte.get(char_idx) {
            Some(byte) => *byte,
            None => self.char_to_byte.last().copied().unwrap_or(0),
        }
    }

    /// UTF-16 [offset, offset + length) → char 下标区间。
    ///
    /// 落在代理对内部的畸形 offset 会被夹到字符边界（宁可多选一个字符，也不切出半个 emoji）。
    fn char_range(&self, offset: i32, length: i32) -> Option<(usize, usize)> {
        if length <= 0 {
            return None;
        }
        let end_unit = (offset.max(0) as usize).saturating_add(length as usize);
        let start_unit = offset.max(0) as usize;
        let cap = self.unit_to_char.last().copied().unwrap_or(0);
        let start = self.unit_to_char.get(start_unit).copied().unwrap_or(cap);
        let end = self.unit_to_char.get(end_unit).copied().unwrap_or(cap);
        if start >= end {
            return None;
        }
        Some((start, end))
    }
}

/// 把实体类型名映射成样式集合（normalize 分支）。
fn entity_style(entity: &TextEntity) -> Style {
    let mut style = Style::default();
    match entity.kind.as_str() {
        "textEntityTypeBold" => style.bold = true,
        "textEntityTypeItalic" => style.italic = true,
        "textEntityTypeUnderline" => style.underline = true,
        "textEntityTypeStrikethrough" => style.strike = true,
        "textEntityTypeSpoiler" => style.spoiler = true,
        "textEntityTypeCode" | "textEntityTypePre" | "textEntityTypePreCode" => {
            style.mono = true;
            style.code = true;
        }
        // 注意大小写：TDLib 的构造器名是 `textEntityTypeBlockQuote` /
        // `textEntityTypeExpandableBlockQuote`（大写 Q，见 assets/td_api.tl:6407/6410）。
        // 表现就是「引用块完全没有底色 / 竖条 / 引号」。小写别名留给历史夹具与 mock。
        "textEntityTypeBlockQuote"
        | "textEntityTypeExpandableBlockQuote"
        | "textEntityTypeBlockquote"
        | "textEntityTypeExpandableBlockquote" => style.quote = true,
        "textEntityTypeMention"
        | "textEntityTypeMentionName"
        | "textEntityTypeHashtag"
        | "textEntityTypeCashtag"
        | "textEntityTypeBotCommand" => style.brand = true,
        "textEntityTypeUrl"
        | "textEntityTypeTextUrl"
        | "textEntityTypeEmailAddress"
        | "textEntityTypePhoneNumber" => {
            style.brand = true;
            style.link = true;
        }
        "textEntityTypeMath" => style.mono = true,
        // 日期实体：Telegram 用链接色显示（正文已由 store 按 formatting_type 重算）。
        "textEntityTypeDateTime" => style.brand = true,
        "textEntityTypeCustomEmoji" => {
            style.custom_emoji = entity.custom_emoji_id.is_some_and(|id| id > 0);
        }
        // MediaTimestamp / 未知类型：原样显示，不加样式
        _ => {}
    }
    style
}

/// 逐字符算出叠加后的样式（同段连续同样式的字符合并成一个 LayoutJob section）。
fn styles_for(entities: &[TextEntity], map: &TextMap, char_count: usize) -> Vec<Style> {
    let mut styles = vec![Style::default(); char_count];
    for entity in entities {
        let Some((lo, hi)) = map.char_range(entity.offset, entity.length) else {
            continue;
        };
        let style = entity_style(entity);
        if style == Style::default() {
            continue;
        }
        for slot in styles.iter_mut().take(hi).skip(lo) {
            slot.merge(style);
        }
    }
    styles
}

/// 引用块实体覆盖的 char 区间（段落级渲染用）。
fn quote_ranges(entities: &[TextEntity], map: &TextMap) -> Vec<(usize, usize)> {
    entities
        .iter()
        .filter(|entity| {
            matches!(
                entity.kind.as_str(),
                // TDLib 构造器名是 `…BlockQuote`（大写 Q）；小写别名兼容历史夹具。
                "textEntityTypeBlockQuote"
                    | "textEntityTypeExpandableBlockQuote"
                    | "textEntityTypeBlockquote"
                    | "textEntityTypeExpandableBlockquote"
            )
        })
        .filter_map(|entity| map.char_range(entity.offset, entity.length))
        .collect()
}

/// 可折叠引用（`textEntityTypeExpandableBlockQuote`）覆盖的 char 区间。
///
/// 普通引用 `textEntityTypeBlockQuote` 一次展开显示，可折叠引用默认只显示 4 行
/// + 底部渐隐 + 右下角箭头，点开后全部显示。
fn expandable_quote_ranges(entities: &[TextEntity], map: &TextMap) -> Vec<(usize, usize)> {
    entities
        .iter()
        .filter(|entity| {
            matches!(
                entity.kind.as_str(),
                "textEntityTypeExpandableBlockQuote" | "textEntityTypeExpandableBlockquote"
            )
        })
        .filter_map(|entity| map.char_range(entity.offset, entity.length))
        .collect()
}

/// 实体路径里一个可点击片段（相对段落起点的 char 区间 + 点击目标）。
#[derive(Debug, Clone)]
struct EntityLink {
    lo: usize,
    hi: usize,
    target: EntityTarget,
}

/// 点击一个实体片段后做什么。
///
/// 行内代码（`textEntityTypeCode`）被包成「点击复制」超链接，所以它和 URL
/// 共用同一套命中检测，只是动作不同。
#[derive(Debug, Clone, PartialEq, Eq)]
enum EntityTarget {
    /// URL / 邮箱 / 提及 / 隐藏用户名：交给 App 解析（跳会话 / 打开浏览器）。
    Open(String),
    /// 行内代码：复制这段代码原文。
    Copy(String),
}

/// 每个字符的点击目标（URL / @用户名 / tg://user?id=… / 行内代码 / 日期）。
///
/// 样式表只描述「看起来像链接」，具体跳到哪由这里决定：
/// - textEntityTypeUrl：实体覆盖的正文；
/// - textEntityTypeTextUrl：实体自带的 url 字段；
/// - textEntityTypeEmailAddress：mailto:；
/// - textEntityTypeMention：@用户名文本；
/// - textEntityTypeMentionName：隐藏用户 id 拼成 tg://user?id=。
/// - textEntityTypeDateTime：没有跳转目的地，点击复制显示的日期文本。
fn link_targets(entities: &[TextEntity], map: &TextMap, text: &str) -> Vec<Option<EntityTarget>> {
    let mut targets = vec![None; map.char_count()];
    for entity in entities {
        let Some((lo, hi)) = map.char_range(entity.offset, entity.length) else {
            continue;
        };
        let slice = || {
            text.get(map.byte(lo)..map.byte(hi))
                .unwrap_or_default()
                .to_owned()
        };
        let target = match entity.kind.as_str() {
            // 行内代码：点击复制该段原文。
            "textEntityTypeCode" => Some(EntityTarget::Copy(slice())),
            "textEntityTypeTextUrl" => {
                (!entity.url.trim().is_empty()).then(|| EntityTarget::Open(entity.url.clone()))
            }
            "textEntityTypeUrl" => Some(EntityTarget::Open(slice())),
            "textEntityTypeEmailAddress" => Some(EntityTarget::Open(format!("mailto:{}", slice()))),
            "textEntityTypePhoneNumber" => Some(EntityTarget::Open(slice())),
            "textEntityTypeMention" => Some(EntityTarget::Open(slice())),
            "textEntityTypeMentionName" => (entity.user_id > 0)
                .then(|| EntityTarget::Open(format!("tg://user?id={}", entity.user_id))),
            "textEntityTypeDateTime" => Some(EntityTarget::Copy(slice())),
            _ => None,
        };
        if let Some(target) = target {
            for slot in targets.iter_mut().take(hi).skip(lo) {
                *slot = Some(target.clone());
            }
        }
    }
    targets
}

/// 按换行把正文切成段落（char 区间，不含换行符）。
///
/// 空行会得到 (lo, lo) 这样的空段落，绘制时补一个行高的空白，保持 pre-wrap 语义。
fn paragraph_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start = 0usize;
    for (idx, ch) in text.chars().enumerate() {
        if ch == '\n' {
            ranges.push((start, idx));
            start = idx + 1;
        }
    }
    ranges.push((start, text.chars().count()));
    ranges
}

/// 正文的排版块：先按换行分段，再在引用实体边界处切开。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LayoutBlock {
    lo: usize,
    hi: usize,
    /// 所属引用实体在 `quote_ranges` 里的下标；None = 普通正文。
    quote: Option<usize>,
    /// 所属引用实体是否可折叠。
    expandable: bool,
}

/// 按引用实体边界把正文切成独立排版块。
///
/// TDLib 的 BlockQuote 是块级实体，但 `formattedText.text` 并不保证在
/// `</blockquote>` 后带上换行（HTML 解析只记录实体范围）。若只按换行分段，
/// 同一段里引用后的普通正文会被「与引用区间相交」一起判成 quoted，整段进
/// 引用容器。这里在引用起止处强制切块；同一个引用实体跨换行切出的多块保留
/// 同一个 `quote` 下标，仍由 `paint_paragraphs` 合并为一个容器。
fn layout_blocks(
    text: &str,
    quotes: &[(usize, usize)],
    expandable_quotes: &[(usize, usize)],
) -> Vec<LayoutBlock> {
    let is_expandable = |quote: &(usize, usize)| expandable_quotes.contains(quote);
    let mut blocks = Vec::new();
    for (lo, hi) in paragraph_ranges(text) {
        if lo == hi {
            // 空行保持空行语义；若引用实体覆盖这个位置，空行仍属于引用容器。
            let quote = quotes.iter().position(|&(qlo, qhi)| qlo < lo && lo < qhi);
            blocks.push(LayoutBlock {
                lo,
                hi,
                quote,
                expandable: quote.is_some_and(|id| is_expandable(&quotes[id])),
            });
            continue;
        }
        let mut spans: Vec<(usize, usize, usize)> = quotes
            .iter()
            .enumerate()
            .filter_map(|(id, &(qlo, qhi))| {
                let start = qlo.max(lo);
                let end = qhi.min(hi);
                (start < end).then_some((start, end, id))
            })
            .collect();
        spans.sort_by_key(|&(start, end, _)| (start, end));
        let mut cursor = lo;
        for (start, end, id) in spans {
            if end <= cursor {
                continue;
            }
            let start = start.max(cursor);
            if cursor < start {
                blocks.push(LayoutBlock {
                    lo: cursor,
                    hi: start,
                    quote: None,
                    expandable: false,
                });
            }
            blocks.push(LayoutBlock {
                lo: start,
                hi: end,
                quote: Some(id),
                expandable: is_expandable(&quotes[id]),
            });
            cursor = end;
        }
        if cursor < hi {
            blocks.push(LayoutBlock {
                lo: cursor,
                hi,
                quote: None,
                expandable: false,
            });
        }
    }
    blocks
}

/// 单段排版：把 char 区间 [lo, hi) 按样式切成 section。
///
/// 返回 (排版结果, 可点击链接的 char 区间[相对段落起点])。
fn paragraph_job(
    text: &str,
    map: &TextMap,
    styles: &[Style],
    targets: &[Option<EntityTarget>],
    lo: usize,
    hi: usize,
    max_w: f32,
    quoted: bool,
    revealed: bool,
    size: f32,
) -> (egui::text::LayoutJob, Vec<EntityLink>, Vec<(usize, usize)>) {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = max_w.max(1.0);
    let mut links = Vec::new();
    let mut spoilers = Vec::new();
    let mut start = lo;
    while start < hi {
        let style = styles.get(start).copied().unwrap_or_default();
        let mut end = start + 1;
        while end < hi && styles.get(end).copied().unwrap_or_default() == style {
            end += 1;
        }
        if style.spoiler {
            spoilers.push((start - lo, end - lo));
        }
        // 剧透不显示原文：文字照常排版（宽度 / 换行稳定），字形画成透明色，
        // 由同一段文字的粒子遮罩顶替（也是「原文画成透明色」）。
        let piece = {
            let from = map.byte(start);
            let to = map.byte(end);
            text.get(from..to).unwrap_or_default().to_owned()
        };
        // 揭示后按普通文字排版，但不再套用 spoiler 的隐藏样式。
        let mut format_style = style;
        if revealed {
            format_style.spoiler = false;
        }
        job.append(&piece, 0.0, style_format(format_style, quoted, size));
        // 链接类实体（URL / 邮箱）与 @提及 / 隐藏用户名都可点：
        // 提及保持品牌色不加下划线，但同样挂手型光标并派发跳转。
        // 行内代码也走这里：把它包成「点击复制」超链接（不画链接色 / 下划线
        // 只挂手型光标 + 复制动作）。
        let target = targets.get(start).and_then(|slot| slot.as_ref());
        if let Some(target) = target {
            // 剧透遮挡期间不挂点击目标，揭示后才可点。
            let visible = !style.spoiler || revealed;
            let clickable = visible
                && (matches!(target, EntityTarget::Copy(_) if style.code)
                    || style.link
                    || style.brand);
            if clickable {
                links.push(EntityLink {
                    lo: start - lo,
                    hi: end - lo,
                    target: target.clone(),
                });
            }
        }
        start = end;
    }
    (job, links, spoilers)
}

/// 绘制一个**非引用**段落（自己分配空间），返回该段最后一行的收尾位置。
fn paint_one_paragraph(
    ui: &mut Ui,
    paragraph: &LayoutParagraph,
    width: f32,
    custom_emojis: &[(usize, usize, i64)],
    spoiler_id: egui::Id,
    spoiler_phase: crate::ui::components::spoiler::RevealPhase,
) -> (egui::Rect, Option<TextTail>) {
    if paragraph.is_empty() {
        // 空段落（原文里的空行）：保留一个行高的空白
        let line_height = super::text_body_size(ui) * 1.4;
        let (rect, _) = ui.allocate_exact_size(egui::vec2(1.0, line_height), egui::Sense::hover());
        return (rect, None);
    }
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(width, paragraph.height()), egui::Sense::hover());
    paint_paragraph_at(
        ui,
        paragraph,
        rect.min,
        custom_emojis,
        spoiler_id,
        spoiler_phase,
    );
    (rect, row_tail(&paragraph.galley, rect.min))
}

/// 在给定原点绘制一个段落（不分配空间，引用块内逐段调用）。
fn paint_paragraph_at(
    ui: &Ui,
    paragraph: &LayoutParagraph,
    origin: egui::Pos2,
    custom_emojis: &[(usize, usize, i64)],
    spoiler_id: egui::Id,
    spoiler_phase: crate::ui::components::spoiler::RevealPhase,
) {
    let galley = &paragraph.galley;
    let char_base = paragraph.char_base;
    let links = &paragraph.links;
    let spoilers = &paragraph.spoilers;
    // 引用块内的正文用 quote_text()（只有底色 / 竖条区分）。
    ui.painter()
        .galley(origin, galley.clone(), theme::text_primary());
    // custom emoji 原字符仅占位排版；就绪后画透明贴图，未缓存/失败时画共享骨架。
    let spans = custom_emojis
        .iter()
        .filter_map(|&(lo, hi, id)| {
            let from = lo.max(char_base);
            let to = hi.min(char_base + galley_char_count(ui, &galley).max(hi));
            (from < to).then(|| (from - char_base, to - char_base, id))
        })
        .collect::<Vec<_>>();
    // `spans` 上面已经换算成相对本段 galley 的 char 下标，所以 char_base 传 0。
    crate::ui::components::emoji::paint_custom_emoji_spans(ui, origin, &galley, 0, &spans);
    let paragraph_rect = egui::Rect::from_min_size(origin, galley.size());
    let hole = match spoiler_phase {
        crate::ui::components::spoiler::RevealPhase::Hidden
        | crate::ui::components::spoiler::RevealPhase::Revealed => None,
        crate::ui::components::spoiler::RevealPhase::Revealing(progress) => Some(
            crate::ui::components::spoiler::reveal_hole(paragraph_rect, progress),
        ),
    };
    // 揭示动画：底图还是隐藏排版（原文透明）；再在中央洞口内叠画可见正文，
    // 洞口外继续由下面的粒子遮罩盖住，形成从中间向外扩散的揭示。
    if let (Some(hole), Some(visible)) = (hole, paragraph.reveal_galley.as_ref()) {
        let clip = hole.intersect(ui.clip_rect());
        if clip.width() > 0.2 && clip.height() > 0.2 {
            ui.painter().with_clip_rect(clip).galley(
                origin,
                visible.clone(),
                theme::text_primary(),
            );
        }
    }
    if !spoilers.is_empty()
        && !matches!(
            spoiler_phase,
            crate::ui::components::spoiler::RevealPhase::Revealed
        )
    {
        paint_spoiler_runs(ui, origin, &galley, spoilers, spoiler_id, hole);
    }
    if let Some(target) = link_hover(ui, origin, &galley, links, char_base) {
        activate(ui, target);
    }
}

/// 剧透字符区间的屏幕矩形：按行切开，逐块画粒子遮罩并挂点击揭示。
fn paint_spoiler_runs(
    ui: &Ui,
    origin: egui::Pos2,
    galley: &egui::Galley,
    spoilers: &[(usize, usize)],
    spoiler_id: egui::Id,
    hole: Option<egui::Rect>,
) {
    let now = ui.input(|input| input.time);
    let style = crate::ui::components::spoiler::text_style(theme::text_primary());
    let mut char_cursor = 0usize;
    for (row_idx, placed) in galley.rows.iter().enumerate() {
        let row_start = char_cursor;
        let row_chars = placed.row.glyphs.len();
        char_cursor = row_start + row_chars + usize::from(placed.ends_with_newline);
        let row_end = row_start + row_chars;
        for (entity_idx, &(lo, hi)) in spoilers.iter().enumerate() {
            let from = lo.max(row_start);
            let to = hi.min(row_end);
            if from >= to {
                continue;
            }
            let mut min_x = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            for glyph in placed
                .row
                .glyphs
                .get((from - row_start)..(to - row_start))
                .unwrap_or_default()
            {
                min_x = min_x.min(glyph.pos.x);
                max_x = max_x.max(glyph.pos.x + glyph.advance_width);
            }
            if !min_x.is_finite() || max_x <= min_x {
                continue;
            }
            let rect = egui::Rect::from_min_max(
                origin + egui::vec2(min_x, placed.pos.y),
                origin + egui::vec2(max_x, placed.pos.y + placed.row.size.y),
            );
            let seed = spoiler_id.value() ^ (entity_idx as u64 + 1);
            if let Some(hole) = hole {
                // 揭示动画中：洞口外仍保留粒子遮罩（同一段落的扩散中心）。
                crate::ui::components::spoiler::paint_seeded_outside(
                    ui,
                    rect,
                    egui::CornerRadius::same(2),
                    now,
                    style,
                    seed,
                    hole,
                );
            } else {
                crate::ui::components::spoiler::paint_seeded(
                    ui,
                    rect,
                    egui::CornerRadius::same(2),
                    now,
                    style,
                    seed,
                );
                let hit = ui
                    .interact(
                        rect,
                        ui.scope_id().with(("msg_spoiler", entity_idx, row_idx)),
                        egui::Sense::click(),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if hit.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                // 正文上还压着选词拖拽层（Sense::drag），egui 会把被它盖住的
                // click 命中吞掉；与 link_hover 同一处理：按全局指针位置 + 层判定。
                let click_pos = ui.ctx().input(|input| {
                    input
                        .pointer
                        .primary_clicked()
                        .then(|| input.pointer.interact_pos())
                        .flatten()
                });
                let pointer_hit = click_pos.is_some_and(|pos| {
                    rect.expand(1.0).contains(pos)
                        && ui
                            .ctx()
                            .layer_id_at(pos)
                            .is_none_or(|layer| layer == ui.layer_id())
                });
                if hit.clicked() || pointer_hit {
                    crate::ui::components::spoiler::reveal(ui.ctx(), spoiler_id, now);
                }
            }
        }
    }
}

/// 执行一个实体点击动作：代码复制走剪贴板 + toast，链接交给 App 解析。
fn activate(ui: &Ui, target: EntityTarget) {
    match target {
        EntityTarget::Open(url) => {
            super::emit_message_event(ui.ctx(), super::MessageUiEvent::OpenLink(url));
        }
        EntityTarget::Copy(text) => {
            let text = text.trim().to_owned();
            if text.is_empty() {
                return;
            }
            ui.ctx().copy_text(text);
            crate::ui::components::toast::success(crate::i18n::tr(
                "TextCopied",
                "已复制文本到剪贴板",
            ));
        }
    }
}

fn entity_click_id() -> egui::Id {
    egui::Id::unique("tdeeeg-message-entity-click")
}

/// 记录一次实体点击；后续同一帧的开菜单判定据此避让。
///
/// 整行右键菜单（[`super::context_pos`]）在开菜单前读它：鼠标右击 / 触控轻点
/// 落在蓝色实体上时，这次输入已经由实体自己消费（打开资料 / 浏览器 / 复制），
/// 不能再弹出消息右键菜单。
fn note_entity_click(ui: &Ui) {
    let frame = ui.ctx().cumulative_frame_nr();
    ui.ctx()
        .data_mut(|data| data.insert_temp(entity_click_id(), frame));
}

/// 本帧是否已经有实体处理掉了这次点击（有的话整行菜单不再弹）。
pub(super) fn entity_consumed_click(ctx: &egui::Context) -> bool {
    let frame = ctx.cumulative_frame_nr();
    ctx.data(|data| data.get_temp::<u64>(entity_click_id()) == Some(frame))
}

/// galley 里可数的字符数（行内 glyph 数 + 换行符）。
fn galley_char_count(_ui: &Ui, galley: &egui::Galley) -> usize {
    galley
        .rows
        .iter()
        .map(|placed| placed.row.glyphs.len() + usize::from(placed.ends_with_newline))
        .sum()
}

/// 给链接片段挂手型光标，点击时返回目标（URL / @用户名 / tg://user?id=… / 代码复制）。
///
/// epaint 的 Row::glyphs 与字符一一对应（不含换行符），所以可以按行累加 char 下标，
/// 再把链接区间映射成若干行内的矩形。
fn link_hover(
    ui: &Ui,
    origin: egui::Pos2,
    galley: &egui::Galley,
    links: &[EntityLink],
    char_base: usize,
) -> Option<EntityTarget> {
    if links.is_empty() {
        return None;
    }
    let mut clicked = None;
    let mut char_cursor = 0usize;
    for (row_idx, placed) in galley.rows.iter().enumerate() {
        let row_start = char_cursor;
        let row_chars = placed.row.glyphs.len();
        char_cursor = row_start + row_chars + usize::from(placed.ends_with_newline);
        let row_end = row_start + row_chars;
        for link in links {
            let from = link.lo.max(row_start);
            let to = link.hi.min(row_end);
            if from >= to {
                continue;
            }
            let mut min_x = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            for glyph in placed
                .row
                .glyphs
                .get((from - row_start)..(to - row_start))
                .unwrap_or_default()
            {
                min_x = min_x.min(glyph.pos.x);
                max_x = max_x.max(glyph.pos.x + glyph.advance_width);
            }
            if !min_x.is_finite() || max_x <= min_x {
                continue;
            }
            let rect = egui::Rect::from_min_max(
                origin + egui::vec2(min_x, placed.pos.y),
                origin + egui::vec2(max_x, placed.pos.y + placed.row.size.y),
            );
            let resp = ui
                .interact(
                    rect,
                    ui.scope_id().with((
                        "msg_link",
                        char_base + link.lo,
                        char_base + link.hi,
                        row_idx,
                    )),
                    egui::Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            // 行内代码 hover 提示「复制」（也是点击复制，走 tr_own 保持多语言）。
            let resp = if matches!(link.target, EntityTarget::Copy(_)) {
                resp.on_hover_text(crate::i18n::tr_own("复制"))
            } else {
                resp
            };
            // 左键 / 触控轻点 / 右键统一按全局指针位置判定：正文上方还压着选词拖拽层
            // （`Sense::drag`），egui 0.38 的命中测试会把被拖拽层盖住的 click 命中吞成
            // None，只认 `Response::clicked()` 的话链接根本点不开、右键也只能弹菜单。
            // 指针在本链接矩形内、且最上层不是别的浮层（菜单 / 弹窗）时算命中；
            // 键盘 / 无障碍的激活仍走 `Response::clicked()`。拖拽选词不是 click，
            // 触控长按也不是（长按属于选词，`secondary_clicked` 的 LONG_TOUCHED 不算）。
            let click_pos = ui.ctx().input(|input| {
                (input.pointer.primary_clicked() || input.pointer.secondary_clicked())
                    .then(|| input.pointer.interact_pos())
                    .flatten()
            });
            let hit = click_pos.is_some_and(|pos| {
                rect.expand(1.0).contains(pos)
                    && ui
                        .ctx()
                        .layer_id_at(pos)
                        .is_none_or(|layer| layer == ui.layer_id())
            });
            if resp.clicked() || hit {
                note_entity_click(ui);
                clicked = Some(link.target.clone());
            }
        }
    }
    clicked
}

/// 样式 → egui 的 TextFormat（包含所有降级处理）。
fn style_format(style: Style, quoted: bool, size: f32) -> egui::TextFormat {
    let base = if style.brand {
        // 话题标签 / 提及 / 命令 / URL：固定链接蓝（#168ACD）。
        // 不跟主题色走 —— 换主题色时消息正文里的标签不该一起变色。
        theme::link()
    } else if quoted {
        // 引用块里的正文仍是正文色（只有底色 / 竖条区分），
        // 引用行和普通行字色一致。
        theme::quote_text()
    } else {
        theme::text_primary()
    };
    let color = if style.custom_emoji && !style.spoiler {
        egui::Color32::TRANSPARENT
    } else if style.spoiler {
        // 字形透明：占位方块只负责排版，视觉由粒子遮罩顶替。
        egui::Color32::TRANSPARENT
    } else if style.bold {
        emphatic(base)
    } else {
        base
    };
    let font_id = if style.mono {
        // 行内代码是「等宽 + 强调字重」：egui 的 FontId 没有字重，只能换到系统
        // Bold 等宽面（`theme::mono_bold_font` 在没有 Bold 面时退回常规等宽）。
        // 字号跟正文一致：不缩字号。
        if style.code {
            theme::mono_bold_font(size)
        } else {
            FontId::monospace((size * MONO_SIZE / TEXT_SIZE).max(6.0))
        }
    } else {
        FontId::proportional(size)
    };
    // 行内代码不铺底色（只有等宽字体 +）。
    let background = egui::Color32::TRANSPARENT;
    // 链接不再画下划线（用户要求）：只认显式的 textEntityTypeUnderline。
    let underline = if style.underline && !style.spoiler {
        Stroke::new(1.0, color)
    } else {
        Stroke::NONE
    };
    let strikethrough = if style.strike && !style.spoiler {
        Stroke::new(1.0, color)
    } else {
        Stroke::NONE
    };
    egui::TextFormat {
        font_id,
        color,
        background,
        // 行内代码不画斜体（只叠 Monospace，不与 Italic 视觉混合）。
        italics: style.italic && !style.spoiler && !style.code,
        underline,
        strikethrough,
        line_height: Some(size * 1.4),
        ..Default::default()
    }
}

/// 加粗降级：egui 默认字体族没有 bold 字重，用「浅色加深 / 深色提亮」制造强调。
fn emphatic(color: egui::Color32) -> egui::Color32 {
    if theme::is_dark() {
        theme::blend(color, egui::Color32::WHITE, 0.35)
    } else {
        theme::blend(color, egui::Color32::BLACK, 0.55)
    }
}

// ── 链接预览卡 ──────────────────────────────────────────────────────────

fn link_preview(ui: &mut Ui, msg_id: i64, preview: &LinkPreview, width: f32) {
    // 卡片底色：bg-black/[0.04]（浅色）/ bg-white/[0.08]（深色）。
    let bg = if theme::is_dark() {
        theme::blend(theme::card_bg(), theme::text_primary(), 0.08)
    } else {
        theme::blend(theme::card_bg(), theme::text_primary(), 0.04)
    };

    // 卡片上下留白（my-1.5）。
    ui.add_space(6.0);

    let inner_w = (width - CARD_PAD_X * 2.0).max(1.0);
    let frame = egui::Frame::new()
        .fill(bg)
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin {
            left: CARD_PAD_X as i8,
            right: CARD_PAD_X as i8,
            top: CARD_PAD_TOP as i8,
            bottom: 0,
        })
        .show(ui, |ui| {
            ui.set_max_width(inner_w);
            // 内容整体右移「色条 + gap」。
            ui.horizontal(|ui| {
                ui.add_space(ACCENT_BAR_W + ACCENT_GAP);
                ui.vertical(|ui| {
                    let col = ui.available_rect_before_wrap();
                    preview_body(ui, preview, col.width().max(1.0), col.left());
                });
            });

            // 底部「查看」：分隔线 + 居中文字（border-t + py-2 + text-sm font-medium）。
            ui.add_space(8.0);
            let line_w = ui.available_width().max(1.0);
            let (line, _) = ui.allocate_exact_size(egui::vec2(line_w, 1.0), egui::Sense::hover());
            ui.painter().line_segment(
                [line.left_center(), line.right_center()],
                Stroke::new(1.0, theme::divider()),
            );
            ui.allocate_ui_with_layout(
                egui::vec2(line_w, CARD_BUTTON_H),
                egui::Layout::centered_and_justified(egui::Direction::TopDown),
                |ui| {
                    ui.label(RichText::new("查看").size(14.0).color(theme::brand()));
                },
            );
        });

    // 左侧主题色条：卡片画完后按卡片矩形补齐整高。
    let rect = frame.response.rect;
    if !preview.url.trim().is_empty() {
        // 有目标地址时整张卡片是链接：点击交给 App 解析跳转。
        let resp = ui
            .interact(
                rect,
                ui.scope_id().with(("msg_link_preview", msg_id)),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if resp.clicked() {
            super::emit_message_event(
                ui.ctx(),
                super::MessageUiEvent::OpenLink(preview.url.clone()),
            );
        }
    }
    // 色条贴卡片左缘：回复块 / 正文引用块的竖条都在消息内容列左缘，
    // 这里不能再加 CARD_PAD_X，否则同一气泡里的三条竖线会错位。
    let bar = egui::Rect::from_min_max(
        egui::pos2(rect.left(), rect.top() + CARD_PAD_TOP),
        egui::pos2(rect.left() + ACCENT_BAR_W, rect.bottom() - 8.0),
    );
    if bar.height() > 1.0 {
        ui.painter()
            .rect_filled(bar, egui::CornerRadius::same(1), theme::brand());
    }
    ui.add_space(6.0);
}

/// 预览卡的文字是否有内容（站点 / 标题 / 署名 / 描述任一非空）。
fn preview_has_text(preview: &LinkPreview) -> bool {
    !preview.site.trim().is_empty()
        || !preview.title.trim().is_empty()
        || !preview.author.trim().is_empty()
        || !preview.description.trim().is_empty()
}

/// 预览卡内容列：按 show_large_media / show_media_above_description 分支排布大图与文字。
///
/// col_w 是内容列宽（已扣掉色条与 gap），col_left 是它的左边界；缩略图贴右时
/// 要用绝对左边界，不能依赖子 Ui 的实际内容宽（短文本时子 Ui 会更窄）。
fn preview_body(ui: &mut Ui, preview: &LinkPreview, col_w: f32, col_left: f32) {
    let has_text = preview_has_text(preview);
    let has_media = preview.photo.is_some();
    // show_large_media 且确实有图才走大图分支（没有媒体时什么都不画）。
    if preview.show_large_media && has_media {
        if preview.show_media_above_description {
            paint_large_preview(ui, preview, col_w);
            if has_text {
                ui.add_space(PREVIEW_GAP + 2.0);
            }
        }
        if has_text {
            preview_text(ui, preview, col_w);
        }
        if !preview.show_media_above_description {
            if has_text {
                ui.add_space(PREVIEW_GAP + 2.0);
            }
            paint_large_preview(ui, preview, col_w);
        }
        return;
    }
    if !has_media {
        if has_text {
            preview_text(ui, preview, col_w);
        }
        return;
    }
    if !has_text {
        // 只有图没有文字：web 小图分支仍是 64×64 缩略图，不留空文字列。
        let (rect, _) =
            ui.allocate_exact_size(egui::Vec2::splat(PREVIEW_THUMB), egui::Sense::hover());
        paint_preview_media(ui, rect, preview);
        return;
    }
    // 小图模式：文字列靠左，64×64 缩略图贴右并与文字列垂直居中
    //（web: flex gap-2 + shrink-0 self-center）。
    let text_w = (col_w - PREVIEW_THUMB - PREVIEW_GAP).max(1.0);
    let text_rect = ui
        .allocate_ui_with_layout(
            egui::vec2(text_w, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_max_width(text_w);
                preview_text(ui, preview, text_w);
            },
        )
        .response
        .rect;
    let top = (text_rect.center().y - PREVIEW_THUMB * 0.5).max(text_rect.top());
    let thumb = egui::Rect::from_min_size(
        egui::pos2(col_left + col_w - PREVIEW_THUMB, top),
        egui::Vec2::splat(PREVIEW_THUMB),
    );
    // 缩略图比文字列高时把行高补上，否则会压到下面的「查看」按钮。
    let extra = thumb.bottom() - ui.cursor().min.y;
    if extra > 0.0 {
        ui.add_space(extra);
    }
    paint_preview_media(ui, thumb, preview);
}

/// 预览卡文字区（站点 / 标题 / 署名 / 描述），按 text_w 限宽排版。
fn preview_text(ui: &mut Ui, preview: &LinkPreview, text_w: f32) {
    if !preview.site.trim().is_empty() {
        // 站点名：text-xs（12px）semibold + 主题色。
        paint_job(
            ui,
            single_job(&preview.site, 12.0, theme::brand(), text_w, 1, 16.0),
        );
        ui.add_space(2.0);
    }
    if !preview.title.trim().is_empty() {
        // 标题：text-sm（14px）semibold leading-5。
        paint_job(
            ui,
            single_job(&preview.title, 14.0, theme::text_primary(), text_w, 0, 20.0),
        );
        ui.add_space(6.0);
    }
    if !preview.author.trim().is_empty() {
        // 署名 / 作者：text-xs opacity-65（用 muted 色压一档）。
        paint_job(
            ui,
            single_job(&preview.author, 12.0, theme::text_muted(), text_w, 1, 16.0),
        );
        ui.add_space(2.0);
    }
    if !preview.description.trim().is_empty() {
        // 描述：text-sm leading-5，最多 8 行后省略。
        paint_job(
            ui,
            single_job(
                &preview.description,
                14.0,
                theme::text_primary(),
                text_w,
                PREVIEW_DESC_ROWS,
                20.0,
            ),
        );
    }
}

/// 大图：占满内容宽，高度按媒体真实比例算并 clamp 到 [MIN, MAX]。
fn paint_large_preview(ui: &mut Ui, preview: &LinkPreview, col_w: f32) {
    let size = preview_media_size(col_w, preview.media_width, preview.media_height);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    paint_preview_media(ui, rect, preview);
}

/// 大图尺寸：宽占满内容列，高度 = 宽 / 真实比例，再夹在 [MIN, MAX] 之间；
/// 宽高缺失时按 4:3 兜底，比例也夹在 1:10…10:1 防止长截图 / 长条把卡片压扁。
fn preview_media_size(col_w: f32, width: i32, height: i32) -> egui::Vec2 {
    let ratio = if width > 0 && height > 0 {
        (width as f32 / height as f32).clamp(0.1, 10.0)
    } else {
        4.0 / 3.0
    };
    let h = (col_w / ratio).clamp(PREVIEW_MEDIA_MIN_H, PREVIEW_MEDIA_MAX_H);
    egui::vec2(col_w.max(1.0), h)
}

/// 画预览媒体（圆角 8）：先铺灰色占位（浅色 / 深色各一档），
/// 再由 media_cache 依次铺 minithumbnail 与下载完成后的真图（不另建线程 / 缓存）。
fn paint_preview_media(ui: &Ui, rect: egui::Rect, preview: &LinkPreview) {
    if rect.width() < 1.0 || rect.height() < 1.0 {
        return;
    }
    let placeholder = if theme::is_dark() {
        theme::blend(theme::card_bg(), theme::text_primary(), 0.12)
    } else {
        theme::blend(theme::card_bg(), theme::text_primary(), 0.08)
    };
    ui.painter().rect_filled(
        rect,
        egui::CornerRadius::same(PREVIEW_MEDIA_RADIUS),
        placeholder,
    );
    if let Some(photo) = preview.photo.as_ref() {
        let _ = super::media_cache::paint(
            ui,
            rect,
            photo.file_id,
            photo.local_path.as_deref(),
            Some(photo),
            egui::CornerRadius::same(PREVIEW_MEDIA_RADIUS),
            true,
            crate::tdlib::queue::Priority::High,
        );
    }
    // 视频 / 动图：中心叠半透明圆 + 播放三角。
    if matches!(
        preview.media_kind,
        LinkPreviewMediaKind::Video | LinkPreviewMediaKind::Animation
    ) {
        let diameter = (rect.width().min(rect.height()) * 0.35).clamp(20.0, 40.0);
        let circle = egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(diameter));
        ui.painter().circle_filled(
            circle.center(),
            diameter * 0.5,
            egui::Color32::from_black_alpha(120),
        );
        icons::paint(
            ui,
            Icon::Play,
            circle.shrink(diameter * 0.3),
            egui::Color32::WHITE,
        );
    }
}

/// 单色单段排版（预览卡的站点 / 标题 / 描述）。
/// max_rows = 0 表示不限行数；> 0 时超出部分用省略号截断。
fn single_job(
    text: &str,
    size: f32,
    color: egui::Color32,
    max_w: f32,
    max_rows: usize,
    line_height: f32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            line_height: Some(line_height),
            ..Default::default()
        },
    );
    job.wrap.max_width = max_w.max(1.0);
    // egui 的 max_rows = 0 表示「一行都不输出」；这里 0 约定为不限行数。
    job.wrap.max_rows = if max_rows == 0 { usize::MAX } else { max_rows };
    if max_rows > 0 {
        job.wrap.overflow_character = Some('…');
    }
    job
}

/// 排版并绘制多行文本，返回占用尺寸（用 allocate_exact_size 占位，保证布局高度正确）。
fn paint_job(ui: &mut Ui, job: egui::text::LayoutJob) -> egui::Vec2 {
    let galley = ui.painter().layout_job(job);
    let size = galley.size();
    if size.x <= 0.0 || size.y <= 0.0 {
        return egui::Vec2::ZERO;
    }
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter()
        .galley(rect.min, galley.clone(), theme::text_primary());
    size
}

fn is_empty_preview(preview: &LinkPreview) -> bool {
    // 只有一张图（没有站点 / 标题 / 署名 / 描述）的预览也要画：图本身就是内容。
    preview.site.trim().is_empty()
        && preview.title.trim().is_empty()
        && preview.author.trim().is_empty()
        && preview.description.trim().is_empty()
        && preview.photo.is_none()
}

// ── 无实体回退路径的手写链接扫描（不引依赖）──────────────────────────────

/// 文本里识别出的一个可点击片段（字节区间，必然落在 char 边界上）。
#[derive(Debug, Clone, Copy)]
struct LinkSpan {
    start: usize,
    end: usize,
}

/// 手写链接扫描（不引依赖）：按空白切 token，逐 token 判定 URL / 邮箱，再剥掉首尾标点。
/// 由 TDLib formattedText.entities 直接给出实体，这里只做无实体演示数据够用的近似。
fn scan_links(text: &str) -> Vec<LinkSpan> {
    let mut spans = Vec::new();
    let mut token_start: Option<usize> = None;
    for (idx, ch) in text.char_indices() {
        if ch.is_whitespace() {
            if let Some(start) = token_start.take() {
                push_link_token(&mut spans, text, start, idx);
            }
        } else if token_start.is_none() {
            token_start = Some(idx);
        }
    }
    if let Some(start) = token_start {
        push_link_token(&mut spans, text, start, text.len());
    }
    spans
}

/// 判定单个 token 是否是链接 / 邮箱，是则记下去掉标点后的区间。
fn push_link_token(spans: &mut Vec<LinkSpan>, text: &str, start: usize, end: usize) {
    let token = &text[start..end];

    // 首部标点（引号 / 左括号）：ASCII 单字节与常见中文标点，按 char 边界推进。
    let mut lead = 0usize;
    for (idx, ch) in token.char_indices() {
        if matches!(
            ch,
            '"' | '\'' | '(' | '[' | '{' | '<' | '“' | '‘' | '「' | '『' | '《' | '（' | '【'
        ) {
            lead = idx + ch.len_utf8();
        } else {
            break;
        }
    }

    // 尾部标点（句号 / 逗号 / 右括号等）：保留合法 URL 结尾字符。
    let mut trail = token.len();
    for (idx, ch) in token.char_indices().rev() {
        if matches!(
            ch,
            '"' | '\''
                | ')'
                | ']'
                | '}'
                | '>'
                | '.'
                | ','
                | ';'
                | ':'
                | '!'
                | '?'
                | '。'
                | '，'
                | '、'
                | '；'
                | '：'
                | '！'
                | '？'
                | '）'
                | '】'
                | '」'
                | '』'
                | '》'
                | '”'
                | '’'
                | '…'
        ) {
            trail = idx;
        } else {
            break;
        }
    }

    if lead >= trail {
        return;
    }
    let core = &token[lead..trail];
    if !looks_like_link(core) {
        return;
    }
    spans.push(LinkSpan {
        start: start + lead,
        end: start + trail,
    });
}

fn looks_like_link(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("tg://")
        || lower.starts_with("www.")
    {
        return true;
    }
    if token.contains('@') {
        return looks_like_email(token);
    }
    looks_like_bare_domain(token)
}

fn looks_like_email(token: &str) -> bool {
    let Some((local, domain)) = token.split_once('@') else {
        return false;
    };
    if local.is_empty() || domain.contains('@') {
        return false;
    }
    if !local
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "._%+-".contains(c))
    {
        return false;
    }
    let Some((_, tld)) = domain.rsplit_once('.') else {
        return false;
    };
    tld.len() >= 2
        && tld.chars().all(|c| c.is_ascii_alphabetic())
        && domain
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
}

/// 裸域名（如 t.me/xxx、github.com）：只看第一个路径段，要求有「点 + 字母顶级域」。
fn looks_like_bare_domain(token: &str) -> bool {
    let host = token.split(['/', '?', '#']).next().unwrap_or_default();
    if host.is_empty() || host.starts_with('.') || !host.contains('.') {
        return false;
    }
    if !host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return false;
    }
    let Some((_, tld)) = host.rsplit_once('.') else {
        return false;
    };
    tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 取出所有命中的链接文本，方便断言。
    fn links(text: &str) -> Vec<&str> {
        scan_links(text)
            .into_iter()
            .map(|span| &text[span.start..span.end])
            .collect()
    }

    fn entity(kind: &str, offset: i32, length: i32) -> TextEntity {
        TextEntity {
            kind: kind.to_owned(),
            offset,
            length,
            url: String::new(),
            ..Default::default()
        }
    }

    fn styles_of(text: &str, entities: &[TextEntity]) -> Vec<Style> {
        let map = TextMap::new(text);
        styles_for(entities, &map, map.char_count())
    }

    fn quote_message(text: &str, entities: Vec<TextEntity>) -> MessageView {
        let mut msg = MessageView {
            id: 9_900,
            date: 1_700_000_000,
            ..Default::default()
        };
        msg.content = MessageContent::Text(TextContent {
            text: text.to_owned(),
            preview: None,
            entities,
        });
        msg
    }

    /// 画一遍正文并取走状态行末行记录；`None` 表示状态行必须另起一行。
    fn draw_tail(msg: &MessageView, width: f32) -> Option<crate::ui::pages::message::LastLine> {
        let mut tail = None;
        egui::__run_test_ui(|ui| {
            ui.set_width(width);
            assert!(draw(ui, msg));
            tail = super::super::take_last_line(ui.ctx(), msg.id);
        });
        tail
    }

    #[test]
    fn detects_url_and_email() {
        assert_eq!(
            links("看这个 https://example.com/a?b=1 谢谢"),
            vec!["https://example.com/a?b=1"]
        );
        assert_eq!(
            links("联系 foo.bar+baz@mail.example.com。"),
            vec!["foo.bar+baz@mail.example.com"]
        );
    }

    #[test]
    fn trims_surrounding_punctuation() {
        assert_eq!(links("（https://t.me/abc）"), vec!["https://t.me/abc"]);
        assert_eq!(links("\"www.example.com\","), vec!["www.example.com"]);
    }

    #[test]
    fn detects_bare_domain() {
        assert_eq!(
            links("见 github.com/tdeeeg 仓库"),
            vec!["github.com/tdeeeg"]
        );
    }

    #[test]
    fn ignores_plain_text() {
        assert!(links("版本 v1.2 已发布，共 3 条").is_empty());
        assert!(links("你好，世界").is_empty());
        assert!(links("a@b").is_empty());
        assert!(links("").is_empty());
    }

    #[test]
    fn handles_multiline() {
        assert_eq!(
            links("第一行\nhttps://a.example.com\n第二行"),
            vec!["https://a.example.com"]
        );
    }

    /// UTF-16 与 char 下标换算：emoji 代理对占 2 个 unit 但只是 1 个 char。
    #[test]
    fn utf16_offsets_handle_surrogate_pairs() {
        let text = "😀重点";
        let map = TextMap::new(text);
        assert_eq!(map.char_count(), 3, "emoji 只算 1 个 char");

        // 「重点」在 UTF-16 里 offset = 2（紧跟在占 2 个 unit 的 emoji 后面）
        let (lo, hi) = map.char_range(2, 2).expect("范围应有效");
        assert_eq!(&text[map.byte(lo)..map.byte(hi)], "重点");

        // 整个 emoji
        let (lo, hi) = map.char_range(0, 2).expect("范围应有效");
        assert_eq!(&text[map.byte(lo)..map.byte(hi)], "😀");

        // 落在代理对中间的畸形 offset：夹到字符边界，不 panic、不切出半个 emoji
        let (lo, hi) = map.char_range(1, 1).expect("应夹到 char 边界");
        assert_eq!((lo, hi), (0, 1));

        // 越界 / 负长度：安全返回 None，不 panic
        assert!(map.char_range(0, 0).is_none());
        assert!(map.char_range(-3, 0).is_none());
        assert!(map.char_range(99, 5).is_none(), "完全越界应丢弃");
        let (lo, hi) = map.char_range(0, 99).expect("超长范围应夹到文本结尾");
        assert_eq!((lo, hi), (0, 3));
    }

    /// 重叠 / 嵌套实体：各项样式取并集，互不覆盖。
    #[test]
    fn overlapping_entities_merge_inward() {
        let entities = [
            entity("textEntityTypeBold", 0, 5),
            entity("textEntityTypeItalic", 1, 3),
            entity("textEntityTypeCode", 2, 1),
        ];
        let styles = styles_of("abcde", &entities);
        assert_eq!(styles.len(), 5);
        assert!(styles[0].bold && !styles[0].italic && !styles[0].mono);
        assert!(styles[1].bold && styles[1].italic && !styles[1].mono);
        assert!(styles[2].bold && styles[2].italic && styles[2].mono && styles[2].code);
        assert!(styles[3].bold && styles[3].italic && !styles[3].mono);
        assert!(styles[4].bold && !styles[4].italic);
    }

    /// 日期实体（`textEntityTypeDateTime`）是蓝色可点实体：样式取品牌色，
    /// 点击目标为「复制显示的日期文本」，
    /// 并且排版后确实注册成可点击片段——否则点了完全没反应。
    #[test]
    fn date_entity_is_clickable_and_copies_text() {
        let text = "5 分钟后";
        let map = TextMap::new(text);
        let mut date = entity("textEntityTypeDateTime", 0, 5);
        date.unix_time = 1_800_000_000;
        let entities = [date];
        let styles = styles_for(&entities, &map, map.char_count());
        assert!(styles[0].brand, "日期实体必须取品牌色");

        let targets = link_targets(&entities, &map, text);
        assert_eq!(
            targets[0].as_ref(),
            Some(&EntityTarget::Copy(text.to_string()))
        );

        let (_, links, _) = paragraph_job(
            text,
            &map,
            &styles,
            &targets,
            0,
            map.char_count(),
            400.0,
            false,
            false,
            TEXT_SIZE,
        );
        assert_eq!(links.len(), 1, "日期实体必须注册成可点击片段");
        assert_eq!((links[0].lo, links[0].hi), (0, 5));
    }

    /// 行内代码要自己画：等宽 + 强调字重、**不带底色**、点击复制。
    ///
    /// 加了 `code_bg` 就会铺一层 6% 文字色的底，而且它是不可点击的，
    /// 会失去「点代码复制」这条交互。
    #[test]
    fn inline_code_has_no_background_and_copies_on_click() {
        let text = "交易号: 20261207000326";
        let map = TextMap::new(text);
        let entities = [entity("textEntityTypeCode", 5, 14)];
        let styles = styles_for(&entities, &map, map.char_count());

        // 代码段：等宽 + 强调字重，且不铺底色。
        let code = style_format(styles[5], false, TEXT_SIZE);
        assert!(
            !matches!(code.font_id.family, egui::FontFamily::Proportional),
            "行内代码必须是等宽面（拿不到系统 Bold 等宽面时退回 Monospace），实际 {:?}",
            code.font_id.family
        );
        assert_eq!(
            code.background,
            egui::Color32::TRANSPARENT,
            "行内代码不能带底色"
        );
        // 正文段不受影响，仍是比例字体、无底色。
        let plain = style_format(styles[0], false, TEXT_SIZE);
        assert_eq!(plain.background, egui::Color32::TRANSPARENT);

        // 点击目标：代码段 → 复制原文；正文段没有目标。
        let targets = link_targets(&entities, &map, text);
        assert_eq!(
            targets[5].as_ref(),
            Some(&EntityTarget::Copy("20261207000326".to_owned()))
        );
        assert!(targets[0].is_none(), "正文不该有点击目标");

        // 排版后代码段要出现在可点击片段里（否则点了没反应）。
        let (job, links, _) = paragraph_job(
            text,
            &map,
            &styles,
            &targets,
            0,
            map.char_count(),
            400.0,
            false,
            false,
            TEXT_SIZE,
        );
        assert_eq!(job.text, text);
        assert_eq!(links.len(), 1, "代码段应注册成可点击片段");
        assert_eq!(links[0].lo, 5);
        assert!(matches!(links[0].target, EntityTarget::Copy(_)));
    }

    /// 剧透：不显示原文，逐字换成实心方块；被遮挡的内容不再注册链接 hover。
    #[test]
    fn spoiler_is_masked_with_blocks() {
        let text = "密码123";
        let map = TextMap::new(text);
        let entities = [entity("textEntityTypeSpoiler", 0, 5)];
        let styles = styles_for(&entities, &map, map.char_count());
        let (job, links, spoilers) = paragraph_job(
            text,
            &map,
            &styles,
            &[],
            0,
            map.char_count(),
            400.0,
            false,
            false,
            TEXT_SIZE,
        );
        // 原文照常排版：宽度和换行才不会在揭示瞬间跳一下。
        assert_eq!(job.text, "密码123");
        assert!(links.is_empty());
        assert_eq!(spoilers, vec![(0, 5)]);
        // 占位方块本身是透明的，粒子遮罩负责视觉。
        assert!(job
            .sections
            .iter()
            .all(|section| section.format.color == egui::Color32::TRANSPARENT));
        assert!(
            job.sections
                .iter()
                .all(|section| section.format.underline == Stroke::NONE
                    && section.format.strikethrough == Stroke::NONE),
            "遮挡块不应带装饰线"
        );
    }

    /// 链接不画下划线（用户要求）：URL / textUrl 实体只保留链接色，
    /// 显式 textEntityTypeUnderline 仍然要有下划线。
    #[test]
    fn link_entities_are_not_underlined() {
        let text = "link";
        let map = TextMap::new(text);
        for kind in ["textEntityTypeUrl", "textEntityTypeTextUrl"] {
            let styles = styles_for(&[entity(kind, 0, 4)], &map, map.char_count());
            let format = style_format(styles[0], false, TEXT_SIZE);
            assert_eq!(format.underline, Stroke::NONE, "{kind} 不应画下划线");
            assert_eq!(format.color, theme::link(), "{kind} 仍应保留链接色");
        }
        // 显式下划线实体不受影响。
        let styles = styles_for(
            &[entity("textEntityTypeUnderline", 0, 4)],
            &map,
            map.char_count(),
        );
        let format = style_format(styles[0], false, TEXT_SIZE);
        assert_ne!(format.underline, Stroke::NONE, "显式下划线实体仍要画线");
    }

    /// 段落切分：空行不能丢，末尾换行要保留一个空段落。
    #[test]
    fn paragraphs_split_and_keep_blank_lines() {
        assert_eq!(
            paragraph_ranges("a\n\nb\n"),
            vec![(0, 1), (2, 2), (3, 4), (5, 5)]
        );
        assert_eq!(paragraph_ranges("单行"), vec![(0, 2)]);
    }

    /// 验收样例：mock chat 1005 的 id=228（粗体「重点」+ textUrl「t.me/tdesign」）。
    #[test]
    fn custom_emoji_spans_map_utf16_entities_to_char_ranges() {
        let text = "hi 😀 there";
        let map = TextMap::new(text);
        let mut emoji = entity("textEntityTypeCustomEmoji", 3, 2);
        emoji.custom_emoji_id = Some(77);
        let spans = custom_emoji_spans(&[emoji], &map);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].1, spans[0].0 + 1);
        assert_eq!(spans[0].2, 77);
        let mut zero = entity("textEntityTypeCustomEmoji", 3, 2);
        zero.custom_emoji_id = Some(0);
        assert!(custom_emoji_spans(&[zero], &map).is_empty());
        assert!(custom_emoji_spans(&[entity("textEntityTypeBold", 0, 2)], &map).is_empty());
    }

    #[test]
    fn custom_emoji_hides_only_replacement_glyph_and_keeps_layout() {
        let text = "hi 😀 😀 there";
        let map = TextMap::new(text);
        let mut emoji = entity("textEntityTypeCustomEmoji", 3, 2);
        emoji.custom_emoji_id = Some(77);
        let styles = styles_for(&[emoji], &map, map.char_count());
        assert!(styles[3].custom_emoji);
        assert!(!styles[5].custom_emoji);
        assert_eq!(
            style_format(styles[3], false, TEXT_SIZE).color,
            egui::Color32::TRANSPARENT
        );
        assert_eq!(
            style_format(styles[5], false, TEXT_SIZE).color,
            theme::text_primary()
        );
        let (job, _, _) = paragraph_job(
            text,
            &map,
            &styles,
            &[],
            0,
            map.char_count(),
            200.0,
            false,
            false,
            TEXT_SIZE,
        );
        assert_eq!(job.text, text);
        let plain = vec![Style::default(); map.char_count()];
        let (plain_job, _, _) = paragraph_job(
            text,
            &map,
            &plain,
            &[],
            0,
            map.char_count(),
            200.0,
            false,
            false,
            TEXT_SIZE,
        );
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let custom = ui.painter().layout_job(job.clone());
            let ordinary = ui.painter().layout_job(plain_job.clone());
            assert_eq!(custom.size(), ordinary.size());
        });
        output.textures_delta.clear();
    }

    #[test]
    fn overlay_without_cached_texture_keeps_layout_and_does_not_panic() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let job = scan_job("custom emoji fallback", 200.0, TEXT_SIZE);
            let galley = ui.painter().layout_job(job);
            let origin = ui.cursor().min;
            let _ = ui.allocate_exact_size(galley.size(), egui::Sense::hover());
            crate::ui::components::emoji::paint_custom_emoji_spans(
                ui,
                origin,
                &galley,
                0,
                &[(0, 1, 12345)],
            );
        });
        output.textures_delta.clear();
    }

    #[test]
    fn mock_228_bold_and_text_url() {
        let text = "重点：周四 14:00 评审，详见 t.me/tdesign";
        let map = TextMap::new(text);
        let entities = [
            entity("textEntityTypeBold", 0, 2),
            TextEntity {
                kind: "textEntityTypeTextUrl".to_owned(),
                offset: 18,
                length: 12,
                url: "https://t.me/tdesign".to_owned(),
                ..Default::default()
            },
        ];
        let styles = styles_for(&entities, &map, map.char_count());
        assert!(styles[0].bold && styles[1].bold);
        assert!(!styles[2].bold, "全角冒号不在粗体范围内");

        let (lo, hi) = map.char_range(18, 12).expect("链接范围应有效");
        assert_eq!(&text[map.byte(lo)..map.byte(hi)], "t.me/tdesign");
        assert!(styles[lo].link && styles[lo].brand);

        let targets = link_targets(&entities, &map, text);
        let (job, links, _) = paragraph_job(
            text,
            &map,
            &styles,
            &targets,
            0,
            map.char_count(),
            400.0,
            false,
            false,
            TEXT_SIZE,
        );
        assert_eq!(job.text, text, "没有剧透时排版文本与原文一致");
        assert_eq!(links.len(), 1);
        assert_eq!((links[0].lo, links[0].hi), (lo, hi));
        assert_eq!(
            links[0].target,
            EntityTarget::Open("https://t.me/tdesign".to_owned())
        );
    }

    /// 没有实体时回退到第一轮的手写扫描，且不产生任何实体样式。
    #[test]
    fn no_entities_falls_back_to_scanner() {
        let map = TextMap::new("看 https://example.com 谢谢");
        let styles = styles_for(&[], &map, map.char_count());
        assert!(styles.iter().all(|style| *style == Style::default()));
        assert_eq!(
            links("看 https://example.com 谢谢"),
            vec!["https://example.com"]
        );
    }

    /// 引用块：整段命中时按段落级渲染（竖条 + 内缩），不参与行内样式。
    #[test]
    fn blockquote_is_paragraph_level() {
        let text = "第一段\n第二段引用";
        let map = TextMap::new(text);
        let entities = [entity("textEntityTypeBlockquote", 4, 5)];
        let quotes = quote_ranges(&entities, &map);
        assert_eq!(quotes, vec![(4, 9)]);
        assert!(
            !quotes.iter().any(|&(qlo, qhi)| qlo < 3 && 0 < qhi),
            "首段不应命中"
        );
        assert!(
            quotes.iter().any(|&(qlo, qhi)| qlo < 9 && 4 < qhi),
            "第二段应命中"
        );
    }

    /// 消息以普通块引用结尾：引用卡片是独立容器，状态行不能再贴进末行。
    #[test]
    fn blockquote_ending_body_keeps_status_out_of_the_card() {
        let text = "资源整理 @ppx114514\ntags:\n#标签 #列表";
        let quote_start = "资源整理 @ppx114514\n".chars().count() as i32;
        let quote_len = (text.chars().count() as i32) - quote_start;
        let msg = quote_message(
            text,
            vec![entity("textEntityTypeBlockQuote", quote_start, quote_len)],
        );

        assert!(
            draw_tail(&msg, 360.0).is_none(),
            "引用块末尾不能把状态行内联进卡片"
        );
    }

    /// 折叠引用命中裁剪时不能继承引用前普通段落的末行。
    ///
    /// 图片这种「标签:」+ 单段长引用不能把时间放进「标签:」那一行（引用卡片上方）；
    /// 这里用窄宽度强制引用折成 4 行以上。
    #[test]
    fn clipped_expandable_quote_does_not_reuse_previous_tail() {
        let plain = "标签:";
        let long = (0..40)
            .map(|index| format!("#标签{index}"))
            .collect::<Vec<_>>()
            .join(" ");
        let text = format!("{plain}\n{long}");
        let quote_start = (plain.chars().count() + 1) as i32;
        let msg = quote_message(
            &text,
            vec![entity(
                "textEntityTypeExpandableBlockQuote",
                quote_start,
                long.chars().count() as i32,
            )],
        );

        assert!(
            draw_tail(&msg, 220.0).is_none(),
            "折叠引用不能复用上一段的 LastLine"
        );
    }

    /// 引用后面还有普通正文时，末尾普通行仍可作为状态行内联位置。
    #[test]
    fn blockquote_followed_by_plain_text_still_offers_inline_tail() {
        let quote = "引用内容";
        let text = format!("{quote}\n正文结尾");
        let msg = quote_message(
            &text,
            vec![entity(
                "textEntityTypeBlockQuote",
                0,
                quote.chars().count() as i32,
            )],
        );

        assert!(
            draw_tail(&msg, 360.0).is_some(),
            "引用后的普通正文应恢复内联状态行"
        );
    }

    /// 标签 / 提及 / 链接用固定链接蓝，不跟主题色走（#168ACD）。
    ///
    /// 若跟主题色走，同一条消息里的标签、引用竖条、引号会各取一个强调色。
    #[test]
    fn brand_entities_use_fixed_link_blue() {
        let previous = theme::is_dark();
        for dark in [false, true] {
            theme::set_dark(dark);
            let mut style = Style::default();
            style.brand = true;
            assert_eq!(
                style_format(style, false, TEXT_SIZE).color,
                theme::link(),
                "标签文字色应为链接蓝（dark={dark}）"
            );
        }
        theme::set_dark(previous);
    }

    /// 引用块正文用正文色（引用行与普通行同色）。
    #[test]
    fn quoted_text_uses_body_color() {
        let previous = theme::is_dark();
        for dark in [false, true] {
            theme::set_dark(dark);
            assert_eq!(
                style_format(Style::default(), true, TEXT_SIZE).color,
                theme::text_primary(),
                "官方客户端引用块不改字色（dark={dark}）"
            );
        }
        theme::set_dark(previous);
    }

    /// 引用容器配色：底色是链接蓝的淡底，竖条 / 引号与链接蓝同色。
    #[test]
    fn quote_shell_colors_follow_theme() {
        let previous = theme::is_dark();
        // 两色的欧氏距离：用来判断「淡底」和「实心强调色」是不是被画成了同一个东西。
        let distance = |a: egui::Color32, b: egui::Color32| {
            let [ar, ag, ab, _] = a.to_srgba_unmultiplied();
            let [br, bg, bb, _] = b.to_srgba_unmultiplied();
            let d = |x: u8, y: u8| (x as f32 - y as f32).powi(2);
            (d(ar, br) + d(ag, bg) + d(ab, bb)).sqrt()
        };
        for dark in [false, true] {
            theme::set_dark(dark);
            assert_eq!(theme::quote_bar(), theme::link(), "竖条 / 引号用链接蓝");
            let fill = theme::quote_fill();
            // 淡底贴近气泡底色（只带一点点蓝），否则引用块会变成一块实心蓝；
            // 深色主题下它自然是「深底带蓝调」，所以断言的是**距离**不是亮度。
            assert!(
                distance(fill, theme::card_bg()) < distance(fill, theme::quote_bar()),
                "引用块底色应更接近卡片底而不是实心链接蓝（dark={dark}）"
            );
            assert!(
                distance(fill, theme::quote_bar()) > 60.0,
                "淡底与竖条要拉开足够的色差，否则引用块边界看不见（dark={dark}）"
            );
        }
        theme::set_dark(previous);
    }

    // ─── 折叠标（箭头）的可见性：只有真的能折叠才显示 ───────────────────────

    /// 与 `paint_paragraphs` 里那两行的判定一致（裁剪态 / 是否显示折叠标）。
    ///
    /// 与绘制代码用**同一个** [`quote_shows_toggle`]：测试断言的正是生产逻辑，
    /// 不是另写一份近似条件。
    fn quote_state(expandable: bool, full_height: f32, open: bool) -> (bool, bool) {
        let collapsed_height = (QUOTE_COLLAPSED_LINES * LINE_HEIGHT).min(full_height);
        let collapsible = quote_shows_toggle(expandable, full_height, collapsed_height);
        (collapsible && !open, collapsible)
    }

    fn quote_full_height(rows: f32) -> f32 {
        rows * LINE_HEIGHT
    }

    /// 1 行 / 2 行 / 恰好等于折叠行数：折叠前后一模一样 → 不画箭头、不给点击区。
    ///
    /// 用户验收原话：「折叠后都没有任何变化的情况也就没有必要显示这个折叠标了」。
    #[test]
    fn short_quote_has_no_toggle() {
        for rows in [1.0, 2.0, QUOTE_COLLAPSED_LINES] {
            let full = quote_full_height(rows);
            // 折叠态与展开态都必须「不裁剪 + 不显示箭头」。
            for open in [false, true] {
                assert_eq!(
                    quote_state(true, full, open),
                    (false, false),
                    "{rows} 行引用（open={open}）不该折叠、也不该有折叠标"
                );
            }
        }
    }

    /// 内容超过折叠高度：折叠态裁剪 + 显示箭头；**展开态仍显示箭头**（用来收起）。
    #[test]
    fn overflowing_quote_shows_toggle_in_both_states() {
        let full = quote_full_height(QUOTE_COLLAPSED_LINES + 1.0);
        assert_eq!(
            quote_state(true, full, false),
            (true, true),
            "超过 4 行：折叠态应裁剪并显示折叠标"
        );
        assert_eq!(
            quote_state(true, full, true),
            (false, true),
            "展开态不裁剪，但折叠标必须留着（否则收不回去）"
        );
    }

    /// 普通引用（`textEntityTypeBlockQuote`）哪怕很长也永远没有折叠标。
    #[test]
    fn plain_blockquote_never_has_toggle() {
        let huge = quote_full_height(50.0);
        for open in [false, true] {
            assert_eq!(quote_state(false, huge, open), (false, false));
        }
    }

    /// 收集一帧里的矩形填充（引用块壳 / 渐隐 / hover 底都是 `Shape::Rect`）。
    fn rect_fills(shapes: &[egui::epaint::ClippedShape]) -> Vec<(egui::Rect, egui::Color32)> {
        fn walk(shape: &egui::Shape, out: &mut Vec<(egui::Rect, egui::Color32)>) {
            match shape {
                egui::Shape::Rect(rect) => out.push((rect.rect, rect.fill)),
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        walk(shape, out);
                    }
                }
                _ => {}
            }
        }
        let mut all = Vec::new();
        for clipped in shapes {
            walk(&clipped.shape, &mut all);
        }
        all
    }

    /// 折叠标悬停**不画底色**（用户验收第 1 条：不要那块灰色圆角底）。
    ///
    /// 直接以 `hovered = true` 调 [`paint_quote_toggle`]，断言的是绘制函数的真实
    /// 输出（不是对源码做文本匹配）。悬停态里除了箭头网格不该有**任何**矩形填充。
    #[test]
    fn quote_toggle_hover_paints_no_background() {
        // 明暗两套 hover 色都要挡住（`theme` 是全局静态，先各取一次再复位）。
        let previous = theme::is_dark();
        let mut hover_candidates = Vec::new();
        for dark in [false, true] {
            theme::set_dark(dark);
            hover_candidates.push(theme::hover_bg());
        }
        theme::set_dark(previous);

        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let rect = egui::Rect::from_min_size(egui::pos2(20.0, 20.0), egui::vec2(200.0, 120.0));
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(400.0, 300.0),
        ));
        let mut output = ctx.run_ui(input, |ui| {
            paint_quote_toggle(ui, rect, false, true);
        });
        output.textures_delta.clear();
        let fills = rect_fills(&output.shapes);
        assert!(
            fills.is_empty(),
            "折叠标悬停只能画箭头，不该有任何矩形填充：{fills:?}"
        );
        assert!(
            !fills
                .iter()
                .any(|(_, fill)| hover_candidates.iter().any(|bg| fill == bg)),
            "尤其不该出现 theme::hover_bg() 的悬浮底：{fills:?}"
        );
    }

    /// TDLib 的引用实体构造器名是 `textEntityTypeBlockQuote`（**大写 Q**）。
    ///
    /// 永远不进 `quote_ranges`，引用块的淡底 / 竖条 / 引号全都不画。
    /// 拼写以 `assets/td_api.tl` 为准，两个 Q 的写法都要认。
    #[test]
    fn tdlib_blockquote_constructors_are_recognized() {
        for kind in [
            "textEntityTypeBlockQuote",
            "textEntityTypeExpandableBlockQuote",
        ] {
            let text = "引用内容";
            let map = TextMap::new(text);
            let entities = [entity(kind, 0, 4)];
            assert_eq!(
                quote_ranges(&entities, &map),
                vec![(0, 4)],
                "{kind} 必须被识别成引用区间"
            );
            let styles = styles_for(&entities, &map, map.char_count());
            assert!(styles[0].quote, "{kind} 必须置 quote 样式");
        }
        // 小写别名（历史夹具 / mock）仍然可用。
        let map = TextMap::new("引用");
        let entities = [entity("textEntityTypeBlockquote", 0, 2)];
        assert_eq!(quote_ranges(&entities, &map), vec![(0, 2)]);
    }

    /// 连续引用段落共用**一个**容器：一个淡底 + 一条竖条 + 一个引号。
    ///
    /// 圆角小方块和一叠引号。
    #[test]
    fn consecutive_quoted_paragraphs_share_one_shell() {
        let text = "[a]：1\n[b]：2\n[c]：3";
        let map = TextMap::new(text);
        let entities = [entity("textEntityTypeBlockquote", 0, 17)];
        let quotes = quote_ranges(&entities, &map);
        let paragraphs = paragraph_ranges(text);
        assert_eq!(paragraphs.len(), 3);
        // 三段都落在同一个引用区间里 → 合并成一个容器。
        let quoted = paragraphs
            .iter()
            .filter(|&&(lo, hi)| quotes.iter().any(|&(qlo, qhi)| qlo < hi && lo < qhi))
            .count();
        assert_eq!(quoted, 3, "三行都应判为引用段落");
    }

    /// 气泡宽度验收：短消息气泡贴住文本宽度，长文本才在 460 处换行。
    #[test]
    fn bubble_shrinks_to_text_width() {
        use crate::ui::pages::message::{row, Neighbors, RowOpts};

        let ctx = egui::Context::default();
        let mut short = MessageView::default();
        short.sender = "栗子".to_owned();
        short.content = MessageContent::Text(TextContent {
            text: "收到，我周四上午先把方案发群里。".to_owned(),
            ..Default::default()
        });
        let mut long = MessageView::default();
        long.sender = "栗子".to_owned();
        long.content = MessageContent::Text(TextContent {
            text: "很长的一段话，用来验证换行位置在气泡上限处。".repeat(8),
            ..Default::default()
        });

        // prev 用同一天、不同发送者：跳过 row() 的日期分隔条，只量气泡行宽。
        let mut prev = MessageView::default();
        prev.sender = "别人".to_owned();
        prev.content = MessageContent::Text(TextContent {
            text: "上一条".to_owned(),
            ..Default::default()
        });

        let mut widths = [0.0f32; 2];
        let mut natural = 0.0f32;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                natural = ui
                    .painter()
                    .layout_job(scan_job(
                        "收到，我周四上午先把方案发群里。",
                        f32::INFINITY,
                        TEXT_SIZE,
                    ))
                    .size()
                    .x;
                for (idx, msg) in [&short, &long].into_iter().enumerate() {
                    let scope = ui.scope(|ui| {
                        row(
                            ui,
                            msg,
                            Neighbors {
                                prev: Some(&prev),
                                ..Neighbors::default()
                            },
                            RowOpts::default(),
                        );
                    });
                    widths[idx] = scope.response.rect.width();
                }
            });
        });
        output.textures_delta.clear();

        // 行宽 = 头像列 36 + 头像与气泡的 8pt 间距 + 气泡（文本宽 + 内边距 20 + 描边 2）
        let expected_short = natural + 36.0 + 8.0 + 20.0 + 2.0;
        assert!(
            (widths[0] - expected_short).abs() <= 10.0,
            "短消息气泡应≈文本宽+内边距：实测 {}，期望 {}（自然宽 {}）",
            widths[0],
            expected_short,
            natural
        );
        assert!(
            widths[0] < BUBBLE_MAX,
            "短消息气泡不能被限宽 Ui 撑到 460，实际 {}",
            widths[0]
        );
        // 长文本：气泡封顶 460（+ 头像列与内边距）
        assert!(
            widths[1] > 440.0 && widths[1] < 560.0,
            "长文本应在气泡上限处换行，实际 {}",
            widths[1]
        );
    }

    /// 无头冒烟：真实走一遍 egui 布局，确认各分支不 panic、bool 返回值正确、
    /// 非文本类型不占高度（子部件契约）。
    #[test]
    fn draw_smoke_headless() {
        use crate::store::message::MediaContent;

        let ctx = egui::Context::default();
        let mut plain_with_preview = MessageView::default();
        plain_with_preview.content = MessageContent::Text(TextContent {
            text: "你好 https://example.com 世界\n第二行 email: a@b.com".to_owned(),
            preview: Some(LinkPreview {
                site: "example.com".to_owned(),
                title: "示例标题".to_owned(),
                description: "示例描述".to_owned(),
                url: "https://example.com".to_owned(),
                above_text: true,
                ..Default::default()
            }),
            entities: Vec::new(),
        });
        let mut empty_text = MessageView::default();
        empty_text.content = MessageContent::Text(TextContent::default());
        let mut media = MessageView::default();
        media.content = MessageContent::Media(MediaContent::default());
        // 实体路径：粗体 + emoji 代理对 + 链接 + 剧透 + 引用块 + 代码
        let mut rich = MessageView::default();
        rich.content = MessageContent::Text(TextContent {
            text: "粗体和😀链接\n第二段引用\ncode段".to_owned(),
            preview: None,
            entities: vec![
                entity("textEntityTypeBold", 0, 2),
                entity("textEntityTypeSpoiler", 2, 1),
                TextEntity {
                    kind: "textEntityTypeTextUrl".to_owned(),
                    offset: 5,
                    length: 2,
                    url: "https://t.me/x".to_owned(),
                    ..Default::default()
                },
                entity("textEntityTypeBlockquote", 8, 5),
                entity("textEntityTypeCode", 14, 4),
            ],
        });

        let mut drawn = [false; 4];
        let mut height = [0.0f32; 4];
        let mut output = ctx.run_ui(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for (idx, msg) in [&plain_with_preview, &empty_text, &media, &rich]
                    .into_iter()
                    .enumerate()
                {
                    let top = ui.cursor().min.y;
                    drawn[idx] = draw(ui, msg);
                    height[idx] = ui.cursor().min.y - top;
                }
            });
        });
        // 无头运行时没人消费纹理增量，必须清掉否则 Drop 会 panic。
        output.textures_delta.clear();

        assert!(drawn[0], "Text 变体应命中（无实体回退路径）");
        assert!(drawn[1], "空文本仍是 Text 变体，需要占位");
        assert!(!drawn[2], "Media 不归本部件，必须返回 false");
        assert!(drawn[3], "实体路径应命中");
        assert!(height[0] > 0.0, "正文必须有可见高度");
        assert!(height[3] > 0.0, "实体正文必须有可见高度");
        assert_eq!(height[2], 0.0, "非本部件不得占空间");
    }

    /// 无头冒烟：预览图三种排布（大图在上 / 大图在下 / 右侧缩略图）都要能排出来，
    /// 高度为正、不 panic。图用空句柄（file_id = 0），不触发任何下载。
    #[test]
    fn link_preview_media_layout_smoke_headless() {
        fn preview(show_large_media: bool, above_description: bool) -> MessageView {
            let mut msg = MessageView::default();
            msg.content = MessageContent::Text(TextContent {
                text: "看这个 https://example.com/x".to_string(),
                preview: Some(LinkPreview {
                    site: "example.com".to_string(),
                    title: "标题".to_string(),
                    author: "作者".to_string(),
                    description: "描述".to_string(),
                    url: "https://example.com/x".to_string(),
                    photo: Some(crate::store::models::AvatarPhoto::default()),
                    media_width: 1280,
                    media_height: 720,
                    show_large_media,
                    show_media_above_description: above_description,
                    ..Default::default()
                }),
                entities: Vec::new(),
            });
            msg
        }
        let messages = [
            preview(true, true),
            preview(true, false),
            preview(false, false),
            preview(false, true),
        ];
        let ctx = egui::Context::default();
        let mut heights = [0.0f32; 4];
        let mut output = ctx.run_ui(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for (idx, msg) in messages.iter().enumerate() {
                    let top = ui.cursor().min.y;
                    assert!(draw(ui, msg), "Text 变体应命中");
                    heights[idx] = ui.cursor().min.y - top;
                }
            });
        });
        // 无头运行时没人消费纹理增量，必须清掉否则 Drop 会 panic。
        output.textures_delta.clear();

        for (idx, height) in heights.iter().enumerate() {
            assert!(
                *height > 64.0,
                "第 {idx} 张预览卡要有正文 + 媒体高度，实际 {height}"
            );
        }
    }
}
