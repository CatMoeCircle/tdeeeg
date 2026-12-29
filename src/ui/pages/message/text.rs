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
//! - 加粗：egui 的 FontId 没有字重，换到系统真的 Bold 字体面（见 `theme::TextWeight`）；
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
/// 预览卡的最小宽度（小图卡片的舒适宽度）：正文再短，卡片也撑到这个宽度。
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
/// 本帧正在绘制的文本消息所带「可即时预览的链接」临时数据 key：
/// `Option<(预览 URL, 标题)>`，供实体点击判断是否走即时预览。
const INSTANT_PREVIEW_URL_ID: &str = "tdeeeg-text-instant-preview";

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
    // 原位替换翻译进行中：原文保持可见，覆盖一层文字扫光 + 淡背景呼吸（对齐官方 replace 模式）。
    let replace_shimmer = matches!(msg.content, MessageContent::Text(_))
        && summary_content.is_none()
        && super::translation::mode(ui.ctx()) == 2
        && super::translation::is_pending(msg.id);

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
        tail = text_body(ui, content, target, msg.id, selectable, replace_shimmer);
    } else if preview.is_none() {
        // 数据缺失（TDLib / mock 的 text 为空）时给可见占位，不留一行空白。
        ui.label(
            RichText::new(crate::i18n::tr_owned("own.message.empty_message"))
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
    replace_shimmer: bool,
) -> Option<TextTail> {
    // 会话内搜索生效期间：正文 / caption 里的命中词和结果列表用同一份高亮底色，
    // 跳过来就能看见命中位置。
    let highlights = super::search::chat_highlight_ranges(ui.ctx(), &content.text);
    let shimmer = replace_shimmer.then(|| ReplaceShimmer {
        time: ui.input(|input| input.time) as f32,
        color: theme::blend(theme::text_primary(), egui::Color32::WHITE, 0.72),
    });
    // 外层气泡在「自己发的消息」里是 right_to_left 布局；逐段绘制时会整段右对齐，
    // 这里统一放进 top_down(Align::Min) 的子 ui，保证每段都从左侧起排。
    let response = ui.allocate_ui_with_layout(
        egui::vec2(width, 0.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            // 行距完全交给 line_height，关掉控件间距，避免每段之间多出默认 3pt。
            ui.spacing_mut().item_spacing.y = 0.0;
            if content.entities.is_empty() {
                scan_body(
                    ui,
                    &content.text,
                    width,
                    msg_id,
                    selectable,
                    &highlights,
                    shimmer,
                )
            } else {
                entity_body(ui, content, width, msg_id, selectable, &highlights, shimmer)
            }
        },
    );
    if let Some(shimmer) = shimmer {
        // 淡品牌色呼吸底：叠在正文区域上，与文字扫光一起表示「正在原位替换」。
        let pulse = 0.5 - 0.5 * (shimmer.time * std::f32::consts::TAU * 1.4).cos();
        ui.painter().rect_filled(
            response.response.rect.expand(1.0),
            6.0,
            theme::brand().gamma_multiply(0.05 + 0.10 * pulse),
        );
        ui.ctx().request_repaint();
    }
    response.inner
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
                &[],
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
            &[],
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

/// 原位替换翻译进行中的扫光参数（与官方 replace 模式一致：1s 线性循环、只落在字形上）。
#[derive(Clone, Copy)]
struct ReplaceShimmer {
    time: f32,
    color: egui::Color32,
}

impl ReplaceShimmer {
    /// 本帧扫光带与给定正文矩形的交集；光带从左向右移动。
    fn clip_rect(self, rect: egui::Rect) -> Option<egui::Rect> {
        let phase = (self.time / 1.0).fract();
        let band = (rect.width() * 0.42).max(36.0);
        let left = rect.left() - band + phase * (rect.width() + band);
        let clip = egui::Rect::from_min_max(
            egui::pos2(left, rect.top()),
            egui::pos2(left + band, rect.bottom()),
        )
        .intersect(rect);
        (clip.width() > 0.5 && clip.height() > 0.5).then_some(clip)
    }
}

/// 生成只用于扫光叠加的排版：字形颜色改成占位色（绘制时统一上高亮色），
/// 原本透明的字形（未揭示的剧透）保持透明，避免扫光把剧透提前露出来。
fn shimmer_job(job: &egui::text::LayoutJob) -> egui::text::LayoutJob {
    let mut out = job.clone();
    for section in &mut out.sections {
        if section.format.color.a() > 0 {
            section.format.color = egui::Color32::PLACEHOLDER;
            // 扫光副本只负责高亮字形，不重复铺搜索命中底色。
            section.format.background = egui::Color32::TRANSPARENT;
        }
    }
    out
}

// ── 无实体回退：手写 URL / 邮箱扫描（第一轮行为）──────────────────────────

/// 没有实体的纯文本：整段排版 + 手写扫描出的链接用主题色高亮。
fn scan_body(
    ui: &mut Ui,
    text: &str,
    width: f32,
    msg_id: i64,
    selectable: bool,
    highlights: &[std::ops::Range<usize>],
    shimmer: Option<ReplaceShimmer>,
) -> Option<TextTail> {
    let job = scan_job(text, width, super::text_body_size(ui), highlights);
    let shimmer_galley = shimmer.map(|_| {
        let shimmer_job = shimmer_job(&job);
        ui.painter().layout_job(shimmer_job)
    });
    let galley = ui.painter().layout_job(job);
    if galley.size().x <= 0.0 || galley.size().y <= 0.0 {
        return None;
    }
    let (rect, _) = ui.allocate_exact_size(galley.size(), egui::Sense::hover());
    ui.painter()
        .galley(rect.min, galley.clone(), theme::text_primary());
    if let (Some(shimmer), Some(shimmer_galley)) = (shimmer, shimmer_galley) {
        if let Some(clip) = shimmer.clip_rect(rect) {
            ui.painter()
                .with_clip_rect(clip.intersect(ui.clip_rect()))
                .galley(rect.min, shimmer_galley, shimmer.color);
        }
    }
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
fn scan_job(
    text: &str,
    max_w: f32,
    size: f32,
    highlights: &[std::ops::Range<usize>],
) -> egui::text::LayoutJob {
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
            append_highlighted(&mut job, text, cursor..span.start, &plain, highlights);
        }
        append_highlighted(&mut job, text, span.start..span.end, &link, highlights);
        cursor = span.end;
    }
    if cursor < text.len() {
        append_highlighted(&mut job, text, cursor..text.len(), &plain, highlights);
    }
    job
}

/// 追加一段文字；命中搜索高亮的字节区间再切成小段，命中段套高亮底色。
fn append_highlighted(
    job: &mut egui::text::LayoutJob,
    text: &str,
    range: std::ops::Range<usize>,
    format: &egui::TextFormat,
    highlights: &[std::ops::Range<usize>],
) {
    let (from, to) = (range.start.min(text.len()), range.end.min(text.len()));
    if highlights.is_empty() || from >= to {
        job.append(&text[from..to], 0.0, format.clone());
        return;
    }
    let mut cursor = from;
    for highlight in highlights {
        if highlight.end <= cursor {
            continue;
        }
        if highlight.start >= to {
            break;
        }
        let lo = highlight.start.max(cursor);
        let hi = highlight.end.min(to);
        if !text.is_char_boundary(lo) || !text.is_char_boundary(hi) {
            continue;
        }
        if lo > cursor {
            job.append(&text[cursor..lo], 0.0, format.clone());
        }
        if hi > lo {
            let mut marked = format.clone();
            marked.background = theme::brand_soft();
            job.append(&text[lo..hi], 0.0, marked);
        }
        cursor = hi;
    }
    if cursor < to {
        job.append(&text[cursor..to], 0.0, format.clone());
    }
}

/// 有实体时的正文：按段落绘制，引用块段落加左侧竖条并内缩。
fn entity_body(
    ui: &mut Ui,
    content: &TextContent,
    width: f32,
    msg_id: i64,
    selectable: bool,
    highlights: &[std::ops::Range<usize>],
    shimmer: Option<ReplaceShimmer>,
) -> Option<TextTail> {
    let text = content.text.as_str();
    let map = TextMap::new(text);
    let styles = styles_for(&content.entities, &map, map.char_count());
    let quotes = quote_ranges(&content.entities, &map);
    let expandable_quotes = expandable_quote_ranges(&content.entities, &map);
    let custom_emojis = custom_emoji_spans(&content.entities, &map);
    let targets = link_targets(&content.entities, &map, text);
    // 本条消息的链接预览若支持即时预览，点正文里与预览同 URL 的链接也直接进入即时预览
    // （与点预览卡一致）；其它链接仍走普通链接分派。
    let instant_preview = content
        .preview
        .as_ref()
        .filter(|preview| preview.instant_view_version != 0 && !preview.url.trim().is_empty())
        .map(|preview| (preview.url.clone(), preview.title.clone()));
    ui.ctx().data_mut(|data| {
        data.insert_temp(egui::Id::unique(INSTANT_PREVIEW_URL_ID), instant_preview);
    });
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
            highlights,
        );
        let shimmer_galley = shimmer.map(|_| {
            let shimmer_job = shimmer_job(&job);
            ui.painter().layout_job(shimmer_job)
        });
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
                highlights,
            );
            Some(ui.painter().layout_job(visible_job))
        } else {
            None
        };
        paragraphs.push(LayoutParagraph {
            galley: ui.painter().layout_job(job),
            reveal_galley,
            shimmer_galley,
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
        shimmer,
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
    /// 原位替换翻译进行中的扫光副本（仅正常字形着色，剧透透明段保持透明）。
    shimmer_galley: Option<std::sync::Arc<egui::Galley>>,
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
    shimmer: Option<ReplaceShimmer>,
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
                shimmer,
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
                    shimmer,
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
    crate::ui::components::telegram_symbols::paint_symbol(
        ui,
        crate::ui::components::telegram_symbols::Symbol::QuoteClose,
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
    /// URL / 文本 URL：左键直接打开，右击 / 触控长按弹链接菜单。
    Link(String),
    /// 邮箱 / 电话 / 提及 / 隐藏用户名：沿用原动作，不弹链接菜单。
    Open(String),
    /// 行内代码：复制这段代码原文。
    Copy(String),
}

/// 每个字符的点击目标（URL / @用户名 / tg://user?id=… / 行内代码 / 日期）。
///
/// 样式表只描述「看起来像链接」，具体跳到哪由这里决定：
/// - textEntityTypeUrl：实体覆盖的正文，归类为链接实体；
/// - textEntityTypeTextUrl：实体自带的 url 字段，归类为链接实体；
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
                let url = entity.url.trim();
                (!url.is_empty()).then(|| EntityTarget::Link(url.to_owned()))
            }
            "textEntityTypeUrl" => {
                let url = slice();
                let url = url.trim();
                (!url.is_empty()).then(|| EntityTarget::Link(url.to_owned()))
            }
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
    highlights: &[std::ops::Range<usize>],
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
        let from = map.byte(start);
        let to = map.byte(end);
        // 揭示后按普通文字排版，但不再套用 spoiler 的隐藏样式。
        let mut format_style = style;
        if revealed {
            format_style.spoiler = false;
        }
        let format = style_format(format_style, quoted, size);
        // 剧透没揭示时正文是透明的，别再往上面铺高亮底色（会露出挡不住的色块）。
        let marks: &[std::ops::Range<usize>] = if style.spoiler && !revealed {
            &[]
        } else {
            highlights
        };
        append_highlighted(&mut job, text, from..to, &format, marks);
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
    shimmer: Option<ReplaceShimmer>,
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
        shimmer,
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
    shimmer: Option<ReplaceShimmer>,
) {
    let galley = &paragraph.galley;
    let char_base = paragraph.char_base;
    let links = &paragraph.links;
    let spoilers = &paragraph.spoilers;
    // 引用块内的正文用 quote_text()（只有底色 / 竖条区分）。
    ui.painter()
        .galley(origin, galley.clone(), theme::text_primary());
    // 原位替换翻译进行中：同一段字形再画一遍高亮副本，只保留扫光带覆盖到的字形，
    // 形成官方 replace 模式那样「光只扫在文字上」的逐行扫光。
    if let (Some(shimmer), Some(shimmer_galley)) = (shimmer, &paragraph.shimmer_galley) {
        let rect = egui::Rect::from_min_size(origin, galley.size());
        if let Some(clip) = shimmer.clip_rect(rect) {
            ui.painter()
                .with_clip_rect(clip.intersect(ui.clip_rect()))
                .galley(origin, shimmer_galley.clone(), shimmer.color);
        }
    }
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
    // 揭示动画：底图还是隐藏排版（原文透明）；再在圆形洞口内叠画可见正文，
    // 洞口外继续由下面的粒子遮罩盖住，形成从中间向外扩散的圆形揭示。
    if let (Some(hole), Some(visible)) = (hole, paragraph.reveal_galley.as_ref()) {
        crate::ui::components::spoiler::paint_in_circle(ui, hole, paragraph_rect, |painter| {
            painter.galley(origin, visible.clone(), theme::text_primary());
        });
    }
    if !spoilers.is_empty()
        && !matches!(
            spoiler_phase,
            crate::ui::components::spoiler::RevealPhase::Revealed
        )
    {
        paint_spoiler_runs(ui, origin, &galley, spoilers, spoiler_id, hole);
    }
    match link_hover(ui, origin, &galley, links, char_base) {
        Some(EntityInteraction::Activate(target)) => activate(ui, target),
        Some(EntityInteraction::OpenLinkMenu { url, anchor }) => {
            super::emit_message_event(
                ui.ctx(),
                super::MessageUiEvent::LinkEntityMenu { url, anchor },
            );
        }
        None => {}
    }
}

/// 剧透字符区间的屏幕矩形：按行切开，逐块画粒子遮罩并挂点击揭示。
fn paint_spoiler_runs(
    ui: &Ui,
    origin: egui::Pos2,
    galley: &egui::Galley,
    spoilers: &[(usize, usize)],
    spoiler_id: egui::Id,
    hole: Option<crate::ui::components::spoiler::RevealHole>,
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
                crate::ui::components::touch::note_hit_target(
                    ui.ctx(),
                    hit.id,
                    hit.interact_rect,
                    ui.layer_id(),
                );
                if hit.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                // 正文上还压着选词拖拽层（Sense::drag），egui 会把被它盖住的
                // click 命中吞掉；与 link_hover 同一处理：原始指针回退必须先确认
                // 这次点击没有被上层屏障 / 别的控件接管。
                let click_pos = ui.ctx().input(|input| {
                    input
                        .pointer
                        .primary_clicked()
                        .then(|| input.pointer.interact_pos())
                        .flatten()
                });
                let pointer_hit = click_pos.is_some_and(|pos| {
                    rect.expand(1.0).contains(pos)
                        && crate::ui::components::touch::raw_pointer_available(
                            ui.ctx(),
                            pos,
                            hit.id,
                            hit.id,
                            ui.layer_id(),
                        )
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
        EntityTarget::Link(url) | EntityTarget::Open(url) => {
            let preview = ui
                .ctx()
                .data(|data| {
                    data.get_temp::<Option<(String, String)>>(egui::Id::unique(
                        INSTANT_PREVIEW_URL_ID,
                    ))
                })
                .flatten();
            if let Some((preview_url, title)) = preview {
                if crate::data::links::same_page(&preview_url, &url) {
                    super::emit_message_event(
                        ui.ctx(),
                        super::MessageUiEvent::OpenInstantView { url, title },
                    );
                    return;
                }
            }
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

fn link_hit_frame_id() -> egui::Id {
    egui::Id::unique("tdeeeg-message-link-menu-hits")
}

#[derive(Clone, Default)]
struct LinkHitFrame {
    frame: u64,
    rects: Vec<egui::Rect>,
}

/// 登记本帧可弹链接菜单的矩形，供触控状态机在按下帧避让选词。
fn note_link_menu_hit(ctx: &egui::Context, rect: egui::Rect) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|data| {
        let hits = data.get_temp_mut_or_default::<LinkHitFrame>(link_hit_frame_id());
        if hits.frame != frame {
            hits.frame = frame;
            hits.rects.clear();
        }
        hits.rects.push(rect);
    });
}

/// 触控按下点是否落在可弹菜单的链接实体上（只认当前帧刚登记的可点击矩形）。
pub(super) fn link_menu_hit_at(ctx: &egui::Context, pos: egui::Pos2) -> bool {
    let frame = ctx.cumulative_frame_nr();
    ctx.data(|data| {
        data.get_temp::<LinkHitFrame>(link_hit_frame_id())
            .is_some_and(|hits| {
                hits.frame == frame && hits.rects.iter().any(|rect| rect.expand(1.0).contains(pos))
            })
    })
}

/// 记录一次实体交互；后续同一帧的开菜单判定据此避让。
///
/// 整行右键菜单（[`super::context_pos`]）在开菜单前读它：鼠标右击 / 触控轻点 /
/// 长按落在蓝色实体上时，这次输入已经由实体自己消费（打开资料 / 浏览器 / 复制 /
/// 链接菜单），不能再弹出消息右键菜单。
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

enum EntityInteraction {
    Activate(EntityTarget),
    OpenLinkMenu { url: String, anchor: egui::Rect },
}

/// 给链接片段挂手型光标，返回本帧实体交互（打开 / 复制 / 弹链接菜单）。
///
/// epaint 的 Row::glyphs 与字符一一对应（不含换行符），所以可以按行累加 char 下标，
/// 再把链接区间映射成若干行内的矩形。
fn link_hover(
    ui: &Ui,
    origin: egui::Pos2,
    galley: &egui::Galley,
    links: &[EntityLink],
    char_base: usize,
) -> Option<EntityInteraction> {
    if links.is_empty() {
        return None;
    }
    let touch_in_frame = crate::ui::components::touch::touch_in_frame(ui.ctx());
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
            )
            .intersect(ui.clip_rect());
            if !rect.is_positive() {
                continue;
            }
            if matches!(link.target, EntityTarget::Link(_)) {
                note_link_menu_hit(ui.ctx(), rect);
            }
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
            // 行内代码 hover 提示「复制」（也是点击复制，走 tr_owned 保持多语言）。
            let resp = if matches!(link.target, EntityTarget::Copy(_)) {
                resp.on_hover_text(crate::i18n::tr_owned("Copy"))
            } else {
                resp
            };
            crate::ui::components::touch::note_hit_target(
                ui.ctx(),
                resp.id,
                resp.interact_rect,
                ui.layer_id(),
            );
            // 鼠标左键 / 触控轻点按全局指针位置判定：正文上方还压着选词拖拽层
            // （`Sense::drag`），egui 0.38 的命中测试会把被拖拽层盖住的 click 命中吞成
            // None；指针在本链接矩形内、且没有被别的命中面 / 上层屏障接管时才算命中。
            // 键盘 / 无障碍的激活仍走 `Response::clicked()`。
            let primary_pos = ui.ctx().input(|input| {
                input
                    .pointer
                    .primary_clicked()
                    .then(|| input.pointer.interact_pos())
                    .flatten()
            });
            let primary_hit = primary_pos.is_some_and(|pos| {
                rect.expand(1.0).contains(pos)
                    && crate::ui::components::touch::raw_pointer_available(
                        ui.ctx(),
                        pos,
                        resp.id,
                        resp.id,
                        ui.layer_id(),
                    )
            });
            // 鼠标右键与触控长按只在 URL / 文本 URL 上弹菜单；其他实体保持原动作。
            if matches!(link.target, EntityTarget::Link(_)) {
                let mouse_secondary_pos = ui.ctx().input(|input| {
                    (!touch_in_frame && input.pointer.secondary_clicked())
                        .then(|| input.pointer.interact_pos())
                        .flatten()
                });
                let secondary_hit = mouse_secondary_pos.is_some_and(|pos| {
                    rect.expand(1.0).contains(pos)
                        && crate::ui::components::touch::raw_pointer_available(
                            ui.ctx(),
                            pos,
                            resp.id,
                            resp.id,
                            ui.layer_id(),
                        )
                });
                if secondary_hit {
                    let EntityTarget::Link(url) = &link.target else {
                        return None;
                    };
                    note_entity_click(ui);
                    return Some(EntityInteraction::OpenLinkMenu {
                        url: url.clone(),
                        anchor: rect,
                    });
                }
                if let Some(origin) = crate::ui::components::touch::long_press(ui.ctx(), &resp) {
                    if !super::text_selection::captures_touch(ui.ctx(), origin) {
                        let EntityTarget::Link(url) = &link.target else {
                            return None;
                        };
                        note_entity_click(ui);
                        return Some(EntityInteraction::OpenLinkMenu {
                            url: url.clone(),
                            anchor: rect,
                        });
                    }
                }
            } else {
                let secondary_pos = ui.ctx().input(|input| {
                    input
                        .pointer
                        .secondary_clicked()
                        .then(|| input.pointer.interact_pos())
                        .flatten()
                });
                let secondary_hit = secondary_pos.is_some_and(|pos| {
                    rect.expand(1.0).contains(pos)
                        && crate::ui::components::touch::raw_pointer_available(
                            ui.ctx(),
                            pos,
                            resp.id,
                            resp.id,
                            ui.layer_id(),
                        )
                });
                if secondary_hit {
                    note_entity_click(ui);
                    return Some(EntityInteraction::Activate(link.target.clone()));
                }
            }
            if resp.clicked() || primary_hit {
                note_entity_click(ui);
                return Some(EntityInteraction::Activate(link.target.clone()));
            }
        }
    }
    None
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
        // 粗体实体落到系统真的 Bold 面（见 `theme::TextWeight`）；
        // 不靠加深颜色模拟加粗。
        if style.bold {
            theme::bold_font(size)
        } else {
            FontId::proportional(size)
        }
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
                    let label = if preview.instant_view_version != 0 {
                        crate::i18n::tr("InstantView", "即时预览")
                    } else {
                        crate::i18n::tr("ActionGiftPremiumView", "查看")
                    };
                    ui.label(RichText::new(label).size(14.0).color(theme::brand()));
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
            let event = if preview.instant_view_version != 0 && !preview.url.trim().is_empty() {
                super::MessageUiEvent::OpenInstantView {
                    url: preview.url.clone(),
                    title: preview.title.clone(),
                }
            } else {
                super::MessageUiEvent::OpenLink(preview.url.clone())
            };
            super::emit_message_event(ui.ctx(), event);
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

/// 预览卡内容列：大图模式下文字在上、媒体在下（底部是卡片自己的按钮行）；
/// 无大图时文字在左、64×64 缩略图贴右。
///
/// col_w 是内容列宽（已扣掉色条与 gap），col_left 是它的左边界；缩略图贴右时
/// 要用绝对左边界，不能依赖子 Ui 的实际内容宽（短文本时子 Ui 会更窄）。
fn preview_body(ui: &mut Ui, preview: &LinkPreview, col_w: f32, col_left: f32) {
    let has_text = preview_has_text(preview);
    let has_media = preview.photo.is_some();
    // show_large_media 且确实有图才走大图分支（没有媒体时什么都不画）。
    if preview.show_large_media && has_media {
        if has_text {
            preview_text(ui, preview, col_w);
            ui.add_space(PREVIEW_GAP + 2.0);
        }
        paint_large_preview(ui, preview, col_w);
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

/// 预览卡文字区（站点 / 标题或署名 / 描述），按 text_w 限宽排版。
///
/// 顶部保持紧凑：标题单行省略；有标题时不再叠一行作者（作者只在没有标题时
/// 占标题位），避免大图上方堆出多层文字。
fn preview_text(ui: &mut Ui, preview: &LinkPreview, text_w: f32) {
    let site = preview.site.trim();
    let title = preview.title.trim();
    let author = preview.author.trim();
    let description = preview.description.trim();
    if !site.is_empty() {
        // 站点名：text-xs（12px）semibold + 主题色。
        paint_job(
            ui,
            single_job(
                site,
                12.0,
                theme::brand(),
                text_w,
                1,
                16.0,
                theme::TextWeight::Bold,
            ),
        );
        if !title.is_empty() || !author.is_empty() || !description.is_empty() {
            ui.add_space(2.0);
        }
    }
    if !title.is_empty() {
        // 标题：13px semibold，单行省略（长标题不再折两行撑高顶部）。
        paint_job(
            ui,
            single_job(
                title,
                13.0,
                theme::text_primary(),
                text_w,
                1,
                18.0,
                theme::TextWeight::Bold,
            ),
        );
        if !description.is_empty() {
            ui.add_space(4.0);
        }
    } else if !author.is_empty() {
        // 没有标题时才用作者占标题位：标题与作者在同一行位二选一。
        paint_job(
            ui,
            single_job(
                author,
                13.0,
                theme::text_primary(),
                text_w,
                1,
                18.0,
                theme::TextWeight::Bold,
            ),
        );
        if !description.is_empty() {
            ui.add_space(4.0);
        }
    }
    if !description.is_empty() {
        // 描述：13px，最多 8 行后省略。
        paint_job(
            ui,
            single_job(
                description,
                13.0,
                theme::text_primary(),
                text_w,
                PREVIEW_DESC_ROWS,
                18.0,
                theme::TextWeight::Regular,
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
    weight: theme::TextWeight,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: theme::font(size, weight),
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
        && (preview.instant_view_version == 0 || preview.url.trim().is_empty())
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
