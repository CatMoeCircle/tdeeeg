//! 富文本版式块：段落 / 标题 / 列表 / 表格 / 折叠 / 引用 / 代码块 / 按钮行 等。
//!
//! 命中本模块负责的块时绘制并返回 true，否则返回 false（媒体块交给 `media`）。
//!
//! # 分工
//!
//! - 本模块只做「块级版式」（字号 / 间距 / 容器 / 表格铺格 / 状态切换）；
//!   行内样式（粗斜体、链接、自定义 emoji、行内按钮、行内公式）一律交给
//!   [`super::inline`] 的 `TextOpts` + `draw`，不在这里重复实现。
//! - 媒体块（`Photo` / `Collage` / `Slideshow` / `Video` / `Animation` / `Audio` /
//!   `VoiceNote` / `Document` / `Map` / `Cover`）返回 false，交给 `media`。
//! - 左右内边距由 [`super::draw_block`] 统一给出（媒体 / 表格出血为 0，其余 10pt），
//!   所以这里拿到的 `ctx.width` 已经是本块**可用内容宽度**，不再自己扣 `PAD_X`。
//!
//! # 递归与状态
//!
//! 所有容器块（引用 / 折叠 / 列表项 / 内嵌帖子）都用 `ctx.child(i)`（或原 `ctx`）
//! 派生子上下文再调 [`super::draw_blocks`]，保证同一条消息里多个块的状态 key 互不冲突；
//! 展开态 / 复选框态走 [`super::BlockCtx::flag`] / [`super::BlockCtx::set_flag`]。
//!
//!
//! - 项目没有 bold 字体：标题的「加粗」用 [`emphatic`] 加深前景 + 略大字号近似；
//! - 图标集没有 `ChevronUp`：details 用 `ChevronRight`→`ChevronDown` 的折叠语义代替
//! 180° 旋转，可展开引用明确是 `rotate-180`，改用 `icons::paint_rotated`
//!   把 `ChevronDown` 直接转 180°；
//! - 没有语法高亮库：代码块只做等宽 + 语言标签 + 复制，不做 token 着色；
//! - 没有 WebView：`Embedded` / `EmbeddedPost` 降级成可点击链接卡（`ui.ctx().open_url`）；
//! - 表格不压缩字体：自然宽超宽时改用横向滚动
//! - `Title` 与 `Header` 同为 28pt，没有 bold 字体无法再加重（Times 系列标题字）
//! - RTL 只覆盖 details 的 chevron 一侧与列表标记列一侧，表格 / 对齐仍按 LTR 处理
//!   （行内双向文本由 `inline` 负责）。

use eframe::egui::{
    self, pos2, Align, Color32, CornerRadius, FontId, Layout, Margin, Pos2, Rect, Sense, Stroke,
    StrokeKind, Ui, UiBuilder, Vec2,
};

use crate::store::models::InlineKeyboardButton;
use crate::store::rich::{
    civil_date, RichAlign, RichBlock, RichListItem, RichRelatedArticle, RichTable, RichText,
    RichVAlign,
};
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::pages::message::button_chip;

use super::{inline, BlockCtx};

/// 宽列的宽度下限。
///
/// 注意：**只有自然宽本身就超过 96 的列**才有这个下限；窄列（棋盘的行列号、单字格）
const TABLE_MIN_COL_WIDTH: f32 = 96.0;
/// 每列额外 1pt 余量（一处引擎量宽、另一处绘制）。
const TABLE_SLOP: f32 = 1.0;
/// 量「自然宽」时的无限宽。
const TABLE_MEASURE_WIDTH: f32 = 100_000.0;
/// 表格列数护栏：TDLib 允许很宽的 colspan，这里截断避免病态 alloc（正常消息 ≤ 10 列）。
const TABLE_MAX_COLUMNS: usize = 64;
/// 表格单元格字号（表格文字用消息正文字号 14pt）。
const TABLE_FONT_SIZE: f32 = 14.0;
/// 表格文字行高系数：空内容格也要占一行（14 × 1.4 ≈ 19.6pt）。
const TABLE_LINE_FACTOR: f32 = 1.4;
/// 棋盘类表格的格子高宽比：棋盘格是 64.5 × 42 px（≈1.54）
/// 行高按「棋盘列宽 ÷ 1.54」给，棋盘既不会扁成一条，也不会涨成整屏方块。
const TABLE_BOARD_CELL_RATIO: f32 = 1.54;
const BUTTON_FONT_SIZE: f32 = 14.0;
/// 列表标记列的宽度下限。
///
/// **只作下限、不作固定值**：列宽实际取「该列表里最宽标记的自然宽度」，再和这个
/// 下限取大者。
///
/// 但那个
/// 24pt 下限在这里会让**所有**标记类型都落到同一个列宽（圆点 6pt、编号 11pt、方框
/// 14pt 全被抬到 24），内容列于是被强行对齐到同一条竖线——正是需求要修的问题。
/// 三类标记的内容偏移是 13.7 / 21.4 / 23.1pt，正好接近
/// 「自然宽 + 8pt 缝」（圆点 6+8=14、编号 11+8=19、方框 14+8=22），所以这里让列宽
/// 真正按标记自然宽度走。
///
/// 下限取 6pt（圆点直径）——三类标记里最窄的就是圆点，下限再大就会把编号和方框
/// 一起抬到同一个值，内容列又被强行对齐了。
const LIST_MARKER_MIN_WIDTH: f32 = LIST_BULLET_SIDE;
/// 标记与内容之间的固定缝（约 8pt：标记右边缘到内容起点）。
const LIST_GAP: f32 = 8.0;
/// 复选框边长（14pt 方框）。
const LIST_CHECKBOX_SIDE: f32 = 14.0;
/// 无序列表圆点半径（3pt）。
const LIST_BULLET_RADIUS: f32 = 3.0;
/// 无序列表圆点的占位宽度（直径）。
const LIST_BULLET_SIDE: f32 = LIST_BULLET_RADIUS * 2.0;
/// 列表标记的字号（有序号的 `label` 与正文同号）。
const LIST_FONT_SIZE: f32 = 14.0;
/// 引用块左侧竖条宽度（3px）。
const QUOTE_BAR: f32 = 3.0;
/// 可展开引用折叠后的行数阈值。
///
/// 按 `maxHeight: '5rem'` 的约定：正文
/// `line-height: 1.4` × `font-size: 14px` = 19.6px/行，5rem（80px）正好 4 行。
const QUOTE_FOLD_ROWS: usize = 4;
/// 折叠标（右下角箭头）的按钮边长。
const QUOTE_TOGGLE_SIDE: f32 = 16.0;
/// 折叠标图标边长。
const QUOTE_TOGGLE_ICON: f32 = 14.0;
/// 折叠标离容器右下角的距离。
const QUOTE_TOGGLE_INSET: f32 = 2.0;
/// 引用块内边距（竖条 3 + 8，右 8，上 4，下 4）。
/// 引用块内边距
/// 右边 24pt 是给右上角引号让位。
const QUOTE_PAD_L: i8 = 8;
const QUOTE_PAD_R: i8 = 24;
const QUOTE_PAD_TOP: i8 = 4;
const QUOTE_PAD_BOTTOM: i8 = 6;

/// 绘制一个非媒体块。
pub fn draw(ui: &mut Ui, block: &RichBlock, ctx: &BlockCtx) -> bool {
    match block {
        RichBlock::Paragraph(text) => {
            paragraph(ui, text, ctx);
            true
        }
        RichBlock::SectionHeading { size, text } => {
            section_heading(ui, text, *size, ctx);
            true
        }
        RichBlock::Header(text) => {
            heading(ui, text, 28.0, true, ctx);
            true
        }
        RichBlock::Subheader(text) => {
            heading(ui, text, 20.0, false, ctx);
            true
        }
        RichBlock::Title(text) => {
            // 与 Header 同档字号，但字重更重（emphatic 更深），视觉上仍是「页面标题」。
            heading(ui, text, 28.0, true, ctx);
            true
        }
        RichBlock::Subtitle(text) => {
            heading(ui, text, 17.0, false, ctx);
            true
        }
        RichBlock::Kicker(text) => {
            kicker(ui, text, ctx);
            true
        }
        RichBlock::Footer(text) => {
            footer(ui, text, ctx);
            true
        }
        RichBlock::Thinking(text) => {
            thinking(ui, text);
            true
        }
        RichBlock::Math(expression) => {
            math_block(ui, expression);
            true
        }
        RichBlock::Preformatted { text, language } => {
            preformatted(ui, text, language, ctx);
            true
        }
        RichBlock::PullQuote { text, credit } => {
            pull_quote(ui, text, credit, ctx);
            true
        }
        RichBlock::BlockQuote { blocks, credit } => {
            block_quote(ui, blocks, credit, ctx);
            true
        }
        RichBlock::ExpandableQuote { text, credit } => {
            expandable_quote(ui, text, credit, ctx);
            true
        }
        RichBlock::List(list) => {
            list_block(ui, &list.items, ctx);
            true
        }
        RichBlock::Details {
            header,
            blocks,
            is_open,
        } => {
            details(ui, header, blocks, *is_open, ctx);
            true
        }
        RichBlock::Table(table) => {
            table_block(ui, table, ctx);
            true
        }
        RichBlock::Divider => {
            divider(ui, ctx.width);
            true
        }
        RichBlock::Anchor(_) => {
            // 不可见锚点：不产生像素，但「已处理」，不能落到「未知块」分支。
            true
        }
        RichBlock::ButtonRow { buttons, align } => {
            button_row(ui, buttons, *align, ctx);
            true
        }
        RichBlock::ChatLink {
            title,
            photo,
            username,
            ..
        } => {
            chat_link(ui, title, photo.as_ref(), username, ctx);
            true
        }
        RichBlock::RelatedArticles { header, articles } => {
            related_articles(ui, header, articles, ctx);
            true
        }
        RichBlock::AuthorDate {
            author,
            publish_date,
        } => {
            author_date(ui, author, *publish_date);
            true
        }
        RichBlock::Embedded { url, caption, .. } => {
            embedded(ui, url, caption, ctx);
            true
        }
        RichBlock::EmbeddedPost {
            url,
            author,
            author_photo,
            date,
            blocks,
            caption,
        } => {
            embedded_post(EmbeddedPostArgs {
                ui,
                url,
                author,
                author_photo: author_photo.as_ref(),
                date: *date,
                blocks,
                caption,
                ctx,
            });
            true
        }
        RichBlock::Unsupported(_) => {
            // 未知块：不占可见空间（占位内容已被 `is_visually_empty` 过滤过，
            // 再画「请升级」占位会破坏气泡留白，故只返回已处理）。
            true
        }
        // ── 媒体块：交给 `media` ──
        RichBlock::Photo(_)
        | RichBlock::Collage { .. }
        | RichBlock::Slideshow { .. }
        | RichBlock::Video(_)
        | RichBlock::Animation(_)
        | RichBlock::Audio(_)
        | RichBlock::VoiceNote(_)
        | RichBlock::Document(_)
        | RichBlock::Map(_)
        | RichBlock::Cover(_) => false,
    }
}

// ───────────────────────────── 基础样式 ─────────────────────────────

/// 强调色：项目没有 bold 字体，用前景再压深/提亮一档近似「粗体」（同
/// `src/ui/message/text.rs::emphatic` 的做法；那边是私有函数，这里保留同款实现）。
fn emphatic(color: Color32) -> Color32 {
    if theme::is_dark() {
        theme::blend(color, Color32::WHITE, 0.35)
    } else {
        theme::blend(color, Color32::BLACK, 0.55)
    }
}

/// 给定宽度下换行后的文本高度（垂直对齐 / 行数判断用）。
fn wrapped_height(ui: &Ui, text: &str, size: f32, wrap_width: f32) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    ui.painter()
        .layout(
            text.to_owned(),
            FontId::proportional(size),
            theme::text_primary(),
            wrap_width.max(1.0),
        )
        .size()
        .y
}

/// 给定宽度下换行后的行数。
fn wrapped_rows(ui: &Ui, text: &str, size: f32, wrap_width: f32) -> usize {
    if text.is_empty() {
        return 0;
    }
    ui.painter()
        .layout(
            text.to_owned(),
            FontId::proportional(size),
            theme::text_primary(),
            wrap_width.max(1.0),
        )
        .rows
        .len()
}

/// 单色纯文本排版（卡片标题 / 描述 / 链接行等：这些是裸字符串而不是 `RichText`）。
///
/// `max_rows == 0` 表示不限行数；`> 0` 时超出部分用省略号截断。
fn paint_plain(ui: &mut Ui, text: &str, size: f32, color: Color32, max_rows: usize) -> Vec2 {
    if text.trim().is_empty() {
        return Vec2::ZERO;
    }
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = ui.available_width().max(1.0);
    if max_rows > 0 {
        job.wrap.max_rows = max_rows;
        job.wrap.overflow_character = Some('…');
    }
    let galley = ui.painter().layout_job(job);
    let size = galley.size();
    if size.x <= 0.0 || size.y <= 0.0 {
        return Vec2::ZERO;
    }
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().galley(rect.min, galley, color);
    size
}

/// 1px 分隔线（Divider 块与 details 结束线共用）。
fn divider(ui: &mut Ui, width: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width.max(1.0), 1.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(0), theme::divider());
}

/// 小号灰色署名行（引用块 / 引言底的「— 出处」）。
fn credit_line(ui: &mut Ui, credit: &RichText, width: f32) {
    if credit.is_empty() {
        return;
    }
    ui.add_space(2.0);
    let mut opts = inline::TextOpts::body(width).with_size(12.0);
    opts.color = theme::text_muted();
    opts.align = Align::Max;
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let _ = inline::draw(ui, credit, &opts);
    });
}

/// 20pt 图标按钮（代码块复制等）：悬停有底色、手型光标、tooltip。
fn icon_button(ui: &mut Ui, icon: Icon, tooltip: &str) -> egui::Response {
    let side = 20.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    let hovered = response.hovered();
    if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), theme::hover_bg());
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    icons::paint(
        ui,
        icon,
        rect.shrink(3.0),
        if hovered {
            theme::text_primary()
        } else {
            theme::text_muted()
        },
    );
    response.on_hover_text(tooltip.to_owned())
}

/// 打开链接（只放行 http/https，避免 `file:` / `javascript:` 一类伪协议）。
fn open_url(ui: &Ui, url: &str) {
    let url = url.trim();
    if url.starts_with("https://") || url.starts_with("http://") {
        if !url.chars().any(char::is_control) {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url.to_owned()));
        }
    }
}

/// 卡片底色（比气泡底再偏一档，和 `text.rs` 的链接预览卡一致）。
fn card_surface() -> Color32 {
    if theme::is_dark() {
        theme::blend(theme::card_bg(), theme::text_primary(), 0.08)
    } else {
        theme::blend(theme::card_bg(), theme::text_primary(), 0.04)
    }
}

// ───────────────────────────── 文本块 ─────────────────────────────

/// 普通段落：正文 14pt，保留 `\n`（由 inline 的流式排版处理）。
fn paragraph(ui: &mut Ui, text: &RichText, ctx: &BlockCtx) {
    let mut opts = inline::TextOpts::body(ctx.width);
    // 只有根级段落才可能是「消息最后一行」，嵌套容器（引用 / 列表 / 折叠）里的
    // 段落不参与状态行落位。
    opts.meta_tail = ctx.depth <= 1;
    let _ = inline::draw(ui, text, &opts);
}

/// 标题类：单行不可折行的「大字号块」。
///
/// `heavy = true` 时用 [`emphatic`] 加深前景，近似 的 SemiBold。
fn heading(ui: &mut Ui, text: &RichText, size: f32, heavy: bool, ctx: &BlockCtx) {
    let mut opts = inline::TextOpts::body(ctx.width).with_size(size);
    opts.color = if heavy {
        emphatic(theme::text_primary())
    } else {
        theme::text_primary()
    };
    let _ = inline::draw(ui, text, &opts);
}

/// 小节标题：字号 `24 - (size-1)*2`（size 1..6 → 24/22/20/18/16/14，clamp 12..24）。
fn section_heading(ui: &mut Ui, text: &RichText, size: i32, ctx: &BlockCtx) {
    let size = (24.0 - (size.clamp(1, 6) - 1) as f32 * 2.0).clamp(12.0, 24.0);
    // 给 section heading 上下各 2pt（`ProcessText` 的 Margin）。
    ui.add_space(2.0);
    let mut opts = inline::TextOpts::body(ctx.width).with_size(size);
    opts.color = emphatic(theme::text_primary());
    let _ = inline::draw(ui, text, &opts);
    ui.add_space(2.0);
}

/// 眉题：12pt 灰色，「大写感」用 ASCII 大写近似（egui 没有 letter-spacing）。
fn kicker(ui: &mut Ui, text: &RichText, ctx: &BlockCtx) {
    let plain = text.plain();
    let upper = plain.to_uppercase();
    if upper != plain {
        // 有 ASCII 字母：直接渲染大写纯文本（kicker 不需要保留行内样式）。
        ui.add(
            egui::Label::new(
                egui::RichText::new(upper)
                    .size(12.0)
                    .color(theme::text_muted()),
            )
            .wrap(),
        );
    } else {
        let mut opts = inline::TextOpts::body(ctx.width).with_size(12.0);
        opts.color = theme::text_muted();
        opts.meta_tail = ctx.depth <= 1;
        let _ = inline::draw(ui, text, &opts);
    }
}

/// 页脚：12pt 灰色，上 2pt。
fn footer(ui: &mut Ui, text: &RichText, ctx: &BlockCtx) {
    ui.add_space(2.0);
    let mut opts = inline::TextOpts::body(ctx.width).with_size(12.0);
    opts.color = theme::text_muted();
    opts.meta_tail = ctx.depth <= 1;
    let _ = inline::draw(ui, text, &opts);
}

/// 「Thinking…」占位：13pt 灰色斜体。
///
/// 这里也只画文字
/// 所以三点动画按「不做」处理，避免一条 pending 消息每帧 `request_repaint`。
fn thinking(ui: &mut Ui, text: &RichText) {
    let plain = text.plain();
    let shown = if plain.trim().is_empty() {
        "…".to_owned()
    } else {
        plain
    };
    ui.add(
        egui::Label::new(
            egui::RichText::new(shown)
                .size(13.0)
                .italics()
                .color(theme::text_muted()),
        )
        .wrap(),
    );
}

/// 块级公式：居中、等宽斜体 16pt；超宽按内容列换行（不做横向滚动，没有 TeX 引擎）。
fn math_block(ui: &mut Ui, expression: &str) {
    if expression.trim().is_empty() {
        return;
    }
    ui.vertical_centered(|ui| {
        ui.add(
            egui::Label::new(
                egui::RichText::new(expression.to_owned())
                    .monospace()
                    .italics()
                    .size(16.0)
                    .color(theme::text_primary()),
            )
            .wrap(),
        );
    });
}

// ───────────────────────────── 代码块 / 引用 ────────────────────────────

/// 代码块：圆角 10、卡片底、1px 边、内边距 10；
/// 顶栏左侧语言标签（空则「代码」），右侧复制按钮；正文等宽 13pt 保留空白。
///
/// 语法高亮**不做**：项目没有高亮库
/// 这里注释说明降级；超宽时用横向滚动，不压缩字体。
fn preformatted(ui: &mut Ui, text: &RichText, language: &str, ctx: &BlockCtx) {
    let code = text.plain();
    let code_color = theme::text_primary();
    let label = if language.trim().is_empty() {
        crate::i18n::tr_owned("own.ui.code")
    } else {
        language.trim().to_owned()
    };
    let inner_width = (ctx.width - 20.0).max(40.0);

    egui::Frame::new()
        .fill(theme::card_bg())
        .stroke(Stroke::new(1.0, theme::divider()))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(inner_width);
            ui.horizontal(|ui| {
                // 行内键盘 / 顶栏这种「图标 + 文字」的紧凑行统一关掉默认 8pt 间距，
                // 间距由下面的 add_space 自己给，避免撑出内容列。
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.label(
                    egui::RichText::new(label)
                        .size(11.5)
                        .color(theme::text_muted()),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, Icon::Copy, &crate::i18n::tr_owned("Copy")).clicked() {
                        ui.ctx().copy_text(code.clone());
                        crate::ui::components::toast::success(crate::i18n::tr(
                            "TextCopied",
                            "已复制文本到剪贴板",
                        ));
                    }
                });
            });
            ui.add_space(4.0);

            let avail = ui.available_width().max(1.0);
            let widest = ui
                .painter()
                .layout_no_wrap(code.clone(), FontId::monospace(13.0), code_color)
                .size()
                .x;
            if widest > avail {
                // 超宽：横向滚动（对代码块的处理同样是「不重排、只滚动」）。
                egui::ScrollArea::horizontal()
                    .id_salt(ctx.key)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(code.clone())
                                .monospace()
                                .size(13.0)
                                .color(code_color),
                        );
                    });
            } else {
                ui.label(
                    egui::RichText::new(code.clone())
                        .monospace()
                        .size(13.0)
                        .color(code_color),
                );
            }
        });
}

/// 淡底引用容器（BlockQuote / ExpandableQuote 共用的外壳），返回 `(内容, 容器矩形)`。
///
/// 圆角 4 + 淡底 + 左 3pt 竖条
/// + 右上角 16pt 引号 + 内边距 (8,4,24,6)。
///
/// # 颜色为什么不用 `theme::brand()`
///
/// 引用块与同一行里的 `#话题标签` 会出现三种互不相干的「强调色」。引用块
/// 是固定的一条淡蓝 + 同色竖条 / 引号，与主题色无关，
/// 所以统一走 `theme::quote_fill()` / `theme::quote_bar()`（见 `theme.rs` 注释）。
fn quote_shell<R>(
    ui: &mut Ui,
    ctx: &BlockCtx,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> (R, Rect) {
    let inner_width = (ctx.width - QUOTE_PAD_L as f32 - QUOTE_PAD_R as f32).max(40.0);
    let fill = theme::quote_fill();
    let frame = egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin {
            left: QUOTE_PAD_L,
            right: QUOTE_PAD_R,
            top: QUOTE_PAD_TOP,
            bottom: QUOTE_PAD_BOTTOM,
        })
        .show(ui, |ui| {
            ui.set_width(inner_width);
            let inside = add_contents(ui);
            inside
        });
    // 左侧竖条：只圆左上 / 左下，和容器圆角对齐。
    let rect = frame.response.rect;
    let bar = Rect::from_min_max(rect.min, pos2(rect.left() + QUOTE_BAR, rect.bottom()));
    ui.painter().rect_filled(
        bar,
        CornerRadius {
            nw: 4,
            sw: 4,
            ne: 0,
            se: 0,
        },
        theme::quote_bar(),
    );
    // 右上角引号：模板里 `FontSize=16`、`Margin=4`、`HorizontalAlignment=Right`。
    let glyph = Rect::from_min_size(
        pos2(rect.right() - 4.0 - 16.0, rect.top() + 4.0),
        Vec2::splat(16.0),
    );
    crate::ui::components::tgico::paint_symbol(
        ui,
        crate::ui::components::tgico::Symbol::QuoteClose,
        glyph,
        theme::quote_bar(),
    );
    (frame.inner, rect)
}

/// 块引用：内容是**块数组**（可含图片等），递归排版；credit 小号右对齐。
///
/// 正文颜色由递归的子块自己决定（`inline::TextOpts::body` → `theme::text_primary()`，
/// 与 `theme::quote_text()` 同值）：引用块正文就是正文色，不压成灰。
fn block_quote(ui: &mut Ui, blocks: &[RichBlock], credit: &RichText, ctx: &BlockCtx) {
    let inner_width = (ctx.width - QUOTE_PAD_L as f32 - QUOTE_PAD_R as f32).max(40.0);
    let _ = quote_shell(ui, ctx, |ui| {
        let inner_ctx = BlockCtx {
            width: inner_width,
            ..*ctx
        };
        super::draw_blocks(ui, blocks, &inner_ctx, false);
        if !credit.is_empty() {
            credit_line(ui, credit, inner_width);
        }
    });
}

/// 折叠行数阈值判定（抽成纯函数：H4 要求脱离 `Ui` 也能断言，见文件末尾单测）。
///
/// 这是**唯一**的阈值判定：折叠（`collapsed`）、渐隐、折叠标（箭头）可见性
/// 全部由它派生，因此不会出现「按 3 判、按 4 折」的错位。
///
/// 恰好 [`QUOTE_FOLD_ROWS`] 行（4 行）折叠前后完全一样，不算「能折叠」——
/// 用户验收：「折叠后都没有任何变化的情况也就没有必要显示这个折叠标了」。
/// 反过来，超过阈值后**展开态仍然显示折叠标**（它由行数决定，与 `open` 无关），
/// 否则展开后就收不回去了。
fn quote_needs_toggle(rows: usize) -> bool {
    rows > QUOTE_FOLD_ROWS
}

/// 可展开引用：默认折叠到 4 行 + 底部渐隐 + 右下角小箭头（展开态存在块自己的状态 key 上）。
///
/// - 折叠高度 `maxHeight: '5rem'`（≈4 行），不再在末行补省略号式的「收起」文字链；
/// - 折叠时叠 `mask-fade-bottom`（`linear-gradient(to bottom, black 70%, transparent 100%)`）；
/// - 右下角是 `absolute bottom-0.5 right-0.5 w-4 h-4`（16pt）图标按钮，图标
///   `w-3.5 h-3.5`（14pt）、展开时 `rotate-180`，不是「展开 / 收起」文字。
///
/// 观感差异明显（折叠态高度、按钮位置、hover 反馈三处都不一致）。
fn expandable_quote(ui: &mut Ui, text: &RichText, credit: &RichText, ctx: &BlockCtx) {
    let open = ctx.flag(ui.ctx(), "quote-open").unwrap_or(false);
    let inner_width = (ctx.width - QUOTE_PAD_L as f32 - QUOTE_PAD_R as f32).max(40.0);
    let rows = wrapped_rows(ui, &text.plain(), 14.0, inner_width);
    // 折叠 / 渐隐 / 折叠标 / 点击区全部由这一条阈值判定派生（见 `quote_needs_toggle`）。
    let needs_toggle = quote_needs_toggle(rows);
    let collapsed = needs_toggle && !open;

    let (text_rect, card) = quote_shell(ui, ctx, |ui| {
        let mut opts = inline::TextOpts::body(inner_width);
        // 引用块正文用正文色（不改引用块字色）。
        opts.color = theme::quote_text();
        let text_rect = if collapsed {
            // 折叠态是 `overflow:hidden` + `max-height:5rem`：**硬裁**在 4 行
            // 不在末行补省略号（那是 `line-clamp` 的行为）。所以这里先按 4 行高度
            // 占位，再把整段文字画进一个被裁到该高度的子 Ui——多出来的行被裁掉，
            // 底部那行由 [`paint_quote_fade`] 渐隐。
            let fold = Rect::from_min_size(
                ui.cursor().min,
                Vec2::new(
                    inner_width,
                    inline::line_height(14.0) * QUOTE_FOLD_ROWS as f32,
                ),
            );
            ui.allocate_exact_size(fold.size(), Sense::hover());
            let mut clipped = ui.new_child(
                UiBuilder::new()
                    .max_rect(fold)
                    .layout(Layout::top_down(Align::Min)),
            );
            clipped.set_clip_rect(clipped.clip_rect().intersect(fold));
            let _ = inline::draw(&mut clipped, text, &opts);
            fold
        } else {
            inline::draw(ui, text, &opts).rect
        };
        if !credit.is_empty() {
            credit_line(ui, credit, inner_width);
        }
        text_rect
    });

    if needs_toggle {
        if collapsed {
            // 渐隐盖住被截断的第 4 行下半部（mask 只作用于正文，不含署名行）。
            paint_quote_fade(ui, text_rect, card);
        }
        if quote_toggle_button(ui, ctx, card, open) {
            ctx.set_flag(ui.ctx(), "quote-open", !open);
            ui.ctx().request_repaint();
        }
    }
}

/// 折叠引用底部的渐隐遮罩：`mask-fade-bottom`。
///
/// `mask-image: linear-gradient(to bottom, black 70%, transparent 100%)` 的语义是
/// 「元素最后 30% 高度里透明度线性降到 0」；egui 的 painter 没有渐变 / 遮罩，只能用
/// 若干等高矩形条近似（每加一层 alpha 越高的引用块底色，等效于给文字逐层压暗）。
/// 取 10 条：再少会看出横向色带，再多也只是白白多几次 `rect_filled`。
fn paint_quote_fade(ui: &Ui, text_rect: Rect, card: Rect) {
    /// 渐隐起始比例。
    const FADE_START: f32 = 0.70;
    /// 渐变条数。
    const BANDS: usize = 10;

    let top = text_rect.top() + text_rect.height() * FADE_START;
    let height = text_rect.bottom() - top;
    if height < 1.0 || text_rect.width() < 1.0 {
        return;
    }
    let fill = theme::quote_fill();
    // 横向铺满内容列（右让出引号位），避免文字提前断行时渐隐带只盖住半行。
    let left = card.left() + QUOTE_PAD_L as f32;
    let right = (card.right() - QUOTE_PAD_R as f32).max(left + 1.0);
    let painter = ui.painter().with_clip_rect(card);
    let band_h = height / BANDS as f32;
    for index in 0..BANDS {
        let alpha = ((index as f32 + 1.0) / BANDS as f32 * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8;
        let band = Rect::from_min_max(
            pos2(left, top + band_h * index as f32),
            pos2(right, top + band_h * (index as f32 + 1.0)),
        );
        painter.rect_filled(
            band,
            CornerRadius::ZERO,
            Color32::from_rgba_unmultiplied(fill.r(), fill.g(), fill.b(), alpha),
        );
    }
}

/// 折叠引用右下角的展开 / 收起按钮，返回是否被点击。
///
/// 几何：按钮 `w-4 h-4`（16pt）、离右下角各 0.5
/// （2pt），图标 `w-3.5 h-3.5`（14pt）；悬停色 `text-gray-400 → text-gray-600`。
///
/// 项目图标集没有 `ChevronUp`，但 [`icons::paint_rotated`] 能把同一个 `ChevronDown`
/// 旋转 180°——正好等价 `rotate-180`，所以这里不再用 `ChevronRight` 做
/// 90° 的降级替身（那是 details 折叠块的处理）。
///
/// **没有悬停底色**：这个箭头只有手型光标 +
/// 图标颜色变深，不铺一块 `theme::hover_bg()` 的圆角矩形。别按 V6 的「圆角 hover」
/// 把它加回来——V6 管的是列表行 / tab 行那种整行悬停，不是这个图标按钮
fn quote_toggle_button(ui: &Ui, ctx: &BlockCtx, card: Rect, open: bool) -> bool {
    let button = quote_toggle_rect(card);
    let response = ui.interact(
        button,
        ui.scope_id().with(("quote-toggle", ctx.key)),
        Sense::click(),
    );
    paint_quote_toggle(ui, button, open, response.hovered());
    response.clicked()
}

/// 折叠标的外观：`hovered` 只改**光标形状 + 图标颜色**，不铺任何底色。
fn paint_quote_toggle(ui: &Ui, button: Rect, open: bool, hovered: bool) {
    if hovered {
        // 只有光标形状 + 颜色变化，不画底（用户的验收要求）。
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    // 悬停是 `text-gray-400 → text-gray-600`（深一档，不是反转成正文色）。
    let color = if hovered {
        theme::blend(theme::text_muted(), theme::text_primary(), 0.55)
    } else {
        theme::text_muted()
    };
    let icon_rect = Rect::from_center_size(button.center(), Vec2::splat(QUOTE_TOGGLE_ICON));
    icons::paint_rotated(
        ui,
        Icon::ChevronDown,
        icon_rect,
        color,
        if open { std::f32::consts::PI } else { 0.0 },
    );
}

/// 折叠标的点击区（容器右下角内缩 `QUOTE_TOGGLE_INSET`，边长 `QUOTE_TOGGLE_SIDE`）。
fn quote_toggle_rect(card: Rect) -> Rect {
    Rect::from_min_size(
        pos2(
            card.right() - QUOTE_TOGGLE_INSET - QUOTE_TOGGLE_SIDE,
            card.bottom() - QUOTE_TOGGLE_INSET - QUOTE_TOGGLE_SIDE,
        ),
        Vec2::splat(QUOTE_TOGGLE_SIDE),
    )
}

/// 拉引（PullQuote）：
///
/// 版式是 `[Auto 开引号][* 正文][Auto 闭引号]` 的三列 Grid、整块
/// `HorizontalAlignment = Center`——卡片宽度**随内容收缩并水平居中**（不是铺满整行）；
/// 底色是引用块淡底（`theme::quote_fill()`）、圆角 8。
///
/// 颜色（同一份 `ProcessPullquote` 的资源）：
/// - 正文：普通消息文字色（容器没有改 Foreground）；
/// - 署名：`PullquoteCreditStyle` → `MessageHeaderForegroundBrush`（链接蓝偏深一档），
/// - 两个引号：`AccentTextBlockStyle` + `Icons.QuoteBlockOpenFilled16` /
///   `QuoteBlockFilled16` 实心字形。
///
/// 底色 / 引号 / 署名都走 `theme::quote_*`（固定链接蓝系），不跟主题色漂移——
/// 理由同 [`quote_shell`]；否则同一块引言里「淡底、引号、署名」三处取色互不相同。
fn pull_quote(ui: &mut Ui, text: &RichText, credit: &RichText, ctx: &BlockCtx) {
    /// 引号字形边长（模板 `FontSize=16` 的实心引号，字形本身比字号窄，按视觉取 10）。
    const MARK: f32 = 10.0;
    /// 卡片左右内边距（模板里引号的 `Margin = 4` 落在这一层）。
    const CARD_PAD_X: f32 = 6.0;
    /// 引号与正文之间的缝：两个引号**夹住**内容块，而不是钉在卡片两端。
    const MARK_GAP: f32 = 8.0;
    /// 正文上 / 下内边距：模板 `text.Margin = (4, 6, 4, 8)`。
    const TEXT_PAD_T: f32 = 6.0;
    const CREDIT_GAP: f32 = 2.0;
    /// 卡片底部内距（正文 / 署名都是 8）。
    const PAD_BOTTOM: f32 = 8.0;
    /// 正文与署名同号：模板只在署名上换了前景色，没有改 FontSize。
    const SIZE: f32 = 14.0;

    // 内容块 = 正文与署名里较宽的那条；两个引号对称地夹在它两侧。
    let gutter = CARD_PAD_X + MARK + MARK_GAP;
    let content_cap = (ctx.width - gutter * 2.0).max(40.0);
    let mut opts = inline::TextOpts::body(content_cap).with_size(SIZE);
    opts.color = theme::quote_text();
    opts.align = Align::Min;
    opts.centered = false;
    let metrics = inline::measure(ui, text, &opts);
    let text_w = metrics
        .natural_width
        .clamp(metrics.min_width.min(content_cap), content_cap);

    let credit_metrics = (!credit.is_empty()).then(|| {
        let mut credit_opts = inline::TextOpts::body(content_cap);
        credit_opts.color = pull_quote_credit_color();
        inline::measure(ui, credit, &credit_opts)
    });

    let content_w = text_w.max(
        credit_metrics
            .map(|m| m.natural_width.min(content_cap))
            .unwrap_or(0.0),
    );
    let card_w = (content_w + gutter * 2.0).min(ctx.width).max(48.0);
    // 内容列：卡片减去左右 gutter 后的实际宽度（正文 / 署名共用一条左缘）。
    let content_area_w = (card_w - gutter * 2.0).max(24.0);
    let mut card_h = TEXT_PAD_T + metrics.height;
    if let Some(m) = credit_metrics {
        card_h += CREDIT_GAP + m.height;
    }
    card_h += PAD_BOTTOM;

    let (row, _) = ui.allocate_exact_size(Vec2::new(ctx.width, card_h), Sense::hover());
    let card = Rect::from_min_size(
        pos2(row.center().x - card_w * 0.5, row.top()),
        Vec2::new(card_w, card_h),
    );
    ui.painter()
        .rect_filled(card, CornerRadius::same(8), theme::quote_fill());

    let content_left = card.left() + gutter;
    let text_rect = Rect::from_min_size(
        pos2(content_left, card.top() + TEXT_PAD_T),
        Vec2::new(content_area_w, metrics.height),
    );
    let mut text_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(text_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    opts.width = content_area_w;
    let _ = inline::draw(&mut text_ui, text, &opts);

    // 引号：两个都贴住内容块——开引号在内容块左侧、对齐第一行；闭引号在内容块右侧、
    // 对齐最后一行（有署名就对齐署名行）。这样正文才是「夹在引号中间」。
    let line_h = inline::line_height(SIZE);
    let first_center = text_rect.top() + line_h * 0.5;
    let last_center = match credit_metrics {
        Some(_) => text_rect.bottom() + CREDIT_GAP + line_h * 0.5,
        None => text_rect.bottom() - line_h * 0.5,
    };
    let accent = theme::quote_bar();
    let open = Rect::from_center_size(
        pos2(card.left() + CARD_PAD_X + MARK * 0.5, first_center),
        Vec2::splat(MARK),
    );
    let close = Rect::from_center_size(
        pos2(
            content_left + content_w + MARK_GAP + MARK * 0.5,
            last_center,
        ),
        Vec2::splat(MARK),
    );
    crate::ui::components::tgico::paint_symbol(
        ui,
        crate::ui::components::tgico::Symbol::QuoteOpen,
        open,
        accent,
    );
    crate::ui::components::tgico::paint_symbol(
        ui,
        crate::ui::components::tgico::Symbol::QuoteClose,
        close,
        accent,
    );

    if let Some(m) = credit_metrics {
        let credit_rect = Rect::from_min_size(
            pos2(content_left, text_rect.bottom() + CREDIT_GAP),
            Vec2::new(content_area_w, m.height),
        );
        let mut credit_ui = ui.new_child(
            UiBuilder::new()
                .max_rect(credit_rect)
                .layout(Layout::top_down(Align::Min)),
        );
        let mut credit_opts = inline::TextOpts::body(credit_rect.width());
        credit_opts.color = pull_quote_credit_color();
        let _ = inline::draw(&mut credit_ui, credit, &credit_opts);
    }
}

/// PullQuote 署名色：
/// 链接蓝「沉一档」的版本——比引号的 accent 暗、比正文带色，不是灰阶。
fn pull_quote_credit_color() -> Color32 {
    if theme::is_dark() {
        theme::blend(theme::quote_bar(), Color32::WHITE, 0.25)
    } else {
        theme::blend(theme::quote_bar(), theme::text_primary(), 0.40)
    }
}

// ───────────────────────────── 折叠块 ─────────────────────────────

/// 折叠块：头行（chevron + header 富文本，整行可点切换）+ 内容 + **恒有** 1px 结束线。
///
/// 图标集没有 `ChevronUp`（lucide 数据里没生成），所以收起用 `ChevronRight`
/// 展开用 `ChevronDown`——90° 的披露语义，代替 的 180° 旋转。
fn details(ui: &mut Ui, header: &RichText, blocks: &[RichBlock], is_open: bool, ctx: &BlockCtx) {
    let open = ctx.flag(ui.ctx(), "open").unwrap_or(is_open);
    let chevron = 16.0;
    let gap = 8.0;
    let header_width = (ctx.width - chevron - gap).max(20.0);
    let row_height = wrapped_height(ui, &header.plain(), 14.0, header_width).max(18.0) + 4.0;

    let (row, response) = ui.allocate_exact_size(Vec2::new(ctx.width, row_height), Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let chevron_rect = if ctx.rtl {
        Rect::from_min_size(
            pos2(row.right() - chevron, row.center().y - chevron * 0.5),
            Vec2::splat(chevron),
        )
    } else {
        Rect::from_min_size(
            pos2(row.left(), row.center().y - chevron * 0.5),
            Vec2::splat(chevron),
        )
    };
    icons::paint(
        ui,
        if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        },
        chevron_rect,
        theme::text_muted(),
    );

    let text_rect = if ctx.rtl {
        Rect::from_min_max(row.min, pos2(row.right() - chevron - gap, row.bottom()))
    } else {
        Rect::from_min_max(pos2(row.left() + chevron + gap, row.top()), row.max)
    };
    let mut text_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(text_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    let mut opts = inline::TextOpts::body(text_rect.width()).with_size(14.0);
    opts.color = emphatic(theme::text_primary());
    let _ = inline::draw(&mut text_ui, header, &opts);

    if response.clicked() {
        ctx.set_flag(ui.ctx(), "open", !open);
        ui.ctx().request_repaint();
    }

    if open {
        ui.add_space(4.0);
        let inner_ctx = BlockCtx {
            width: ctx.width,
            ..*ctx
        };
        super::draw_blocks(ui, blocks, &inner_ctx, false);
        ui.add_space(8.0);
    }
    // 结束线：的 DetailsBlock 模板无论开合都画。
    divider(ui, ctx.width);
}

// ───────────────────────────── 列表 ─────────────────────────────

/// 列表：标记列（Auto，≥24）+ 固定 8pt 缝 + 内容列，项间 4pt。
///
/// - 有序：直接用 TDLib 下发的 `item.label`（本地不生成编号）；
/// - 无序（label 为 `•` 或空）：画 3pt 圆点；
/// - `has_checkbox`：14pt 圆角方框 + 勾，点击切换（状态存在 `ctx.child(i)` 的 `"checked"`，
/// 初值取 `item.is_checked`；复选框本身只读，这里按需求做成可切换）。
///
/// # 标记列是 Auto 宽，不是固定 24
///
/// 列宽取「该列表里最宽的标记」（Auto，下限 24），内容列紧跟其后。所以**不同标记类型的内容起点本来就不同**
/// （圆点列表 Δ=37、有序号 Δ=35、复选框 Δ=30）——内容不能强行对到
/// 一条竖线上，否则「对/不对」的复选框会被拉到圆点的位置、和标记挤在一起。
fn list_block(ui: &mut Ui, items: &[RichListItem], ctx: &BlockCtx) {
    // 该列表内最宽的标记决定标记列宽度（Auto + MinWidth 24）。
    let marker_width = items
        .iter()
        .map(|item| marker_natural_width(ui, item))
        .fold(LIST_MARKER_MIN_WIDTH, f32::max);
    let content_width = (ctx.width - marker_width - LIST_GAP).max(40.0);
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            ui.add_space(4.0);
        }
        let item_ctx = ctx.child(index);
        let inner_ctx = BlockCtx {
            width: content_width,
            ..item_ctx
        };
        ui.horizontal_top(|ui| {
            // 标记列 + 内容列的总宽正好等于 ctx.width，不能再叠 egui 的 8pt 默认间距。
            ui.spacing_mut().item_spacing.x = 0.0;
            if !ctx.rtl {
                list_marker(ui, item, &item_ctx, marker_width);
                ui.add_space(LIST_GAP);
            }
            ui.allocate_ui_with_layout(
                Vec2::new(content_width, 0.0),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(content_width);
                    super::draw_blocks(ui, &item.blocks, &inner_ctx, false);
                },
            );

            if ctx.rtl {
                ui.add_space(LIST_GAP);
                list_marker(ui, item, &item_ctx, marker_width);
            }
        });
    }
}

/// 一个标记的自然宽度（用于 Auto 列宽）。
///
/// 复选框固定 14pt；圆点占 6pt（直径）；有序号按 `label` 的实际排版宽度。
fn marker_natural_width(ui: &Ui, item: &RichListItem) -> f32 {
    if item.has_checkbox {
        return LIST_CHECKBOX_SIDE;
    }
    let label = item.label.trim();
    if label.is_empty() || label == "•" {
        return LIST_BULLET_SIDE;
    }
    ui.painter()
        .layout_no_wrap(
            label.to_owned(),
            FontId::proportional(LIST_FONT_SIZE),
            theme::text_primary(),
        )
        .size()
        .x
}

/// 列表项左侧标记列（文本编号 / 圆点 / 复选框）。
///
/// `column_width` 是本列表的标记列宽（Auto 撑开，见 [list_block]）。三类标记都从
/// **列左边缘**起画（左对齐），所以标记本身齐平；内容列在固定
/// `LIST_GAP` 之后，位置随列宽自然变化。
fn list_marker(ui: &mut Ui, item: &RichListItem, item_ctx: &BlockCtx, column_width: f32) {
    let sense = if item.has_checkbox {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(column_width, 18.0), sense);
    let top = rect.top() + 1.0;
    // 三类标记都从列左边缘开始（左对齐）。
    let left = rect.left();

    if item.has_checkbox {
        let checked = item_ctx
            .flag(ui.ctx(), "checked")
            .unwrap_or(item.is_checked);
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if response.clicked() {
            item_ctx.set_flag(ui.ctx(), "checked", !checked);
        }
        let box_rect = Rect::from_min_size(pos2(left, top + 1.0), Vec2::splat(LIST_CHECKBOX_SIDE));
        if checked {
            ui.painter()
                .rect_filled(box_rect, CornerRadius::same(4), theme::brand());
            icons::paint(ui, Icon::Check, box_rect.shrink(2.0), theme::on_brand());
        } else {
            ui.painter().rect_stroke(
                box_rect,
                CornerRadius::same(4),
                Stroke::new(
                    1.5,
                    theme::blend(theme::divider(), theme::text_muted(), 0.5),
                ),
                StrokeKind::Inside,
            );
        }
        return;
    }

    let label = item.label.trim();
    if label.is_empty() || label == "•" {
        // 无序列表：3pt 圆点，从列左边缘起。
        let center = pos2(left + LIST_BULLET_RADIUS, top + 8.0);
        ui.painter()
            .circle_filled(center, LIST_BULLET_RADIUS, theme::text_muted());
        return;
    }

    // 有序列表：编号从列左边缘起。
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        FontId::proportional(LIST_FONT_SIZE),
        theme::text_primary(),
    );
    ui.painter()
        .galley(pos2(left, top), galley, theme::text_primary());
}

// ───────────────────────────── 表格 ─────────────────────────────

/// 表格铺格后的一格：`col/row` 是网格坐标，`cols/rows` 是跨格数，
/// `src_row/src_cell` 指回 `RichTable::cells` 里真正存放文本的那一格。
struct Placement {
    row: usize,
    col: usize,
    cols: usize,
    rows: usize,
    src_row: usize,
    src_cell: usize,
    /// 该格内容在解出的列宽下的排版高度（不含内边距）。
    text_height: f32,
}

/// 表格几何：列宽 / 行高 / 总尺寸。
struct TableLayout {
    placements: Vec<Placement>,
    col_w: Vec<f32>,
    row_h: Vec<f32>,
    total_w: f32,
    total_h: f32,
}

/// 表格：列宽 解（自然宽 → 压缩 → 横向滚动）。
///
/// - 每列先取「单元格文字的自然宽度」（`inline::measure`，不是 `plain()`：棋子 / 表情 /
/// 文内按钮都按真实尺寸算），再定下限：
///   `min = max(最长词, min(自然宽, 96))` —— 只有**本来就宽**的列才享受 96pt 下限，
///   8×8 棋盘因此要 10×96=960pt，只能横向滚动、一屏只看得见 4 列。
/// - 自然总宽 ≤ 可用宽：按自然宽比例拉伸铺满（气泡是定宽的，由父容器拉伸）；
///   总宽超出：先把每列压到文字宽的三分之二附近，压不下去才横向滚动（与 TableRoot 同）。
/// - 1px 折叠边框（只画内部行/列边界 + 外框，避免双线），外角圆角 4；
/// - `is_compact` → 内边距 (4,2)，否则 (8,4)；
/// - `is_striped` 隔行淡底（0 基偶数行）
///   `is_header` 行强调底色；
/// - `colspan` / `rowspan` 自行铺格，`text == None` 的格子跳过（被合并格覆盖）；
/// - caption 在表格上方居中（表格 caption 是裸 `RichText`，不是 `RichCaption`）。
fn table_block(ui: &mut Ui, table: &RichTable, ctx: &BlockCtx) {
    if !table.caption.is_empty() {
        // 表格是出血块，标题同样要让出 [super::CAPTION_INSET]。
        let band = (ctx.width - super::CAPTION_INSET * 2.0).max(80.0);
        let left = super::CAPTION_INSET.min((ctx.width - 80.0).max(0.0) * 0.5);
        let rect = ui.available_rect_before_wrap();
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(egui::Rect::from_min_size(
                    egui::pos2(rect.left() + left, rect.top()),
                    egui::vec2(band, 0.0),
                ))
                .layout(egui::Layout::top_down(egui::Align::Center)),
            |ui| {
                ui.set_width(band);
                let mut opts = inline::TextOpts::body(band).with_size(13.0);
                opts.color = theme::text_muted();
                opts.align = Align::Center;
                opts.centered = true;
                let _ = inline::draw(ui, &table.caption, &opts);
            },
        );
        ui.add_space(4.0);
    }
    if table.cells.is_empty() {
        return;
    }
    let pad = if table.is_compact {
        (4.0f32, 2.0f32)
    } else {
        (8.0f32, 4.0f32)
    };
    let Some(layout) = build_table_layout(ui, table, pad, ctx.width) else {
        return;
    };
    if layout.total_h <= 0.0 || layout.total_w <= 0.0 {
        return;
    }

    if layout.total_w > ctx.width + 0.5 {
        // 超宽：横向滚动（不压缩字体）。
        egui::ScrollArea::horizontal()
            .id_salt(ctx.key)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                draw_table_grid(ui, table, &layout, pad);
            });
    } else {
        draw_table_grid(ui, table, &layout, pad);
    }
}

/// 铺格 + 解列宽 + 量行高。空表（没有任何可见格）返回 `None`。
fn build_table_layout(
    ui: &Ui,
    table: &RichTable,
    pad: (f32, f32),
    available: f32,
) -> Option<TableLayout> {
    let rows = table.cells.len();
    if rows == 0 {
        return None;
    }
    let mut occupied: Vec<Vec<bool>> = vec![Vec::new(); rows];
    let mut placements: Vec<Placement> = Vec::new();
    let mut col_count = 0usize;
    // 棋盘类表格的判据：绝大多数格子只放「对象」（自定义 emoji / 文内按钮），
    // 没有正文。象棋机器人的棋盘就是 8×8 个 `richTextButton` + 自定义 emoji。
    let mut object_cells = 0usize;
    let mut filled_cells = 0usize;

    for (row_index, row_cells) in table.cells.iter().enumerate() {
        let mut col = 0usize;
        for (cell_index, cell) in row_cells.iter().enumerate() {
            // 找到本行第一个未被上面 rowspan 占用的列。
            while occupied
                .get(row_index)
                .and_then(|row| row.get(col))
                .copied()
                .unwrap_or(false)
            {
                col += 1;
            }
            if col >= TABLE_MAX_COLUMNS {
                break;
            }
            // `text == None` 是「被合并占位」的格子：它只描述左侧 colspan 盖住的槽，
            // 不能再按「下一个空列」新建一格，否则后面的格会被挤到右边、凭空多出列。
            // 判据：TDLib 的二维数组是一行一格（含被盖住的槽），所以 `cell_index`
            // 就是它原来的列位；列位小于当前空列说明它确实被合并掉了 → 直接跳过。
            if cell.text.is_none() && cell_index < col {
                continue;
            }
            let cols = (cell.colspan.max(1) as usize)
                .min(TABLE_MAX_COLUMNS - col)
                .max(1);
            let span_rows = (cell.rowspan.max(1) as usize).min(rows - row_index);
            for rr in row_index..(row_index + span_rows) {
                let occupied_row = &mut occupied[rr];
                if occupied_row.len() < col + cols {
                    occupied_row.resize(col + cols, false);
                }
                for cc in col..(col + cols) {
                    occupied_row[cc] = true;
                }
            }
            placements.push(Placement {
                row: row_index,
                col,
                cols,
                rows: span_rows,
                src_row: row_index,
                src_cell: cell_index,
                text_height: 0.0,
            });
            if let Some(text) = cell.text.as_ref().filter(|text| !text.is_empty()) {
                filled_cells += 1;
                if is_object_only_text(text) {
                    object_cells += 1;
                }
            }
            col += cols;
            col_count = col_count.max(col);
        }
    }
    if col_count == 0 || placements.is_empty() {
        return None;
    }

    let border = if table.is_bordered { 1.0 } else { 0.0 };
    // 每格的固定开销：左右内边距 + 尾边边框（第 0 列还有表格左边框）+ 1pt slop
    // （调用方用一套引擎量、另一套引擎画）。
    let overhead =
        |column: usize| pad.0 * 2.0 + border + TABLE_SLOP + if column == 0 { border } else { 0.0 };

    // 1) 逐格测量：自然宽（不换行）与最窄宽（最长词）。
    let mut min_w = vec![0.0f32; col_count];
    let mut natural_w = vec![0.0f32; col_count];
    let mut spans: Vec<(usize, usize, f32, f32)> = Vec::new();
    for placement in &placements {
        let Some(text) = table.cells[placement.src_row][placement.src_cell]
            .text
            .as_ref()
        else {
            continue;
        };
        if text.is_empty() {
            continue;
        }
        let mut opts = inline::TextOpts::body(TABLE_MEASURE_WIDTH).with_size(TABLE_FONT_SIZE);
        opts.meta_tail = false;
        let measured = inline::measure(ui, text, &opts);
        let extra = overhead(placement.col);
        let min = measured.min_width + extra;
        let natural = measured.natural_width + extra;
        if placement.cols == 1 {
            min_w[placement.col] = min_w[placement.col].max(min);
            natural_w[placement.col] = natural_w[placement.col].max(natural);
        } else {
            spans.push((placement.col, placement.cols, min, natural));
        }
    }
    // 跨列格只要求「所跨列之和」装得下，按列均摊补足（TableColumns.Grow）。
    for (column, colspan, min, natural) in spans {
        grow_columns(&mut min_w, column, colspan, min);
        grow_columns(&mut natural_w, column, colspan, natural);
    }
    for column in 0..col_count {
        // 只有自然宽已经超过 96 的列才有 96pt 下限；窄列保持自然宽。
        min_w[column] = min_w[column].max(natural_w[column].min(TABLE_MIN_COL_WIDTH));
    }

    // 2) 解列宽（三种结局）。
    let total_natural: f32 = natural_w.iter().sum();
    let mut col_w = vec![0.0f32; col_count];
    if total_natural <= available || total_natural <= 0.0 {
        // 放得下：按自然宽比例铺满可用宽度（气泡定宽，等价于父容器 stretch）。
        let ratio = if total_natural > 0.0 {
            available / total_natural
        } else {
            1.0
        };
        for column in 0..col_count {
            col_w[column] = natural_w[column] * ratio;
        }
        if total_natural <= 0.0 {
            let even = available / col_count as f32;
            col_w.iter_mut().for_each(|width| *width = even);
        }
    } else {
        let text = if col_count == 2 {
            available / 2.0 - 4.0 * pad.0
        } else {
            available / 1.5
        };
        let mut deficit = vec![0.0f32; col_count];
        let mut floor_total = 0.0f32;
        for column in 0..col_count {
            col_w[column] = natural_w[column]
                .min((text + overhead(column)).max(min_w[column]))
                .max(min_w[column]);
            deficit[column] = natural_w[column] - col_w[column];
            floor_total += col_w[column];
        }
        if floor_total < available {
            // 还有余量：多出来的宽度按缺口均摊（一列吃饱再给下一列）。
            let mut extra = available - floor_total;
            let epsilon = 0.5;
            while extra > epsilon {
                let active = deficit.iter().filter(|value| **value > 0.0).count();
                if active == 0 {
                    break;
                }
                let step = extra / active as f32;
                for column in 0..col_count {
                    if deficit[column] <= 0.0 {
                        continue;
                    }
                    let delta = deficit[column].min(step).min(extra);
                    col_w[column] += delta;
                    deficit[column] -= delta;
                    extra -= delta;
                }
            }
        }
    }

    // 3) 行高：按解出的列宽重新排版每格文字，跨行格不足的行高补到最后一行。
    let mut row_h = vec![0.0f32; rows];
    let mut spanning: Vec<usize> = Vec::new();
    for (index, placement) in placements.iter_mut().enumerate() {
        let span_width: f32 = col_w[placement.col..(placement.col + placement.cols).min(col_count)]
            .iter()
            .sum();
        let inner_width = (span_width - pad.0 * 2.0).max(8.0);
        let cell = &table.cells[placement.src_row][placement.src_cell];
        placement.text_height = match cell.text.as_ref() {
            Some(text) if !text.is_empty() => {
                let mut opts = inline::TextOpts::body(inner_width).with_size(TABLE_FONT_SIZE);
                opts.meta_tail = false;
                opts.align = match cell.align {
                    RichAlign::Center => Align::Center,
                    RichAlign::Right => Align::Max,
                    RichAlign::Left | RichAlign::Stretch => Align::Min,
                };
                inline::measure(ui, text, &opts).height
            }
            // 空内容格（`text: null` 的占位格 / 空 RichText）仍占一行：
            // 行高照常，避免空内容格把表单行压成 4px 细线。
            _ => TABLE_FONT_SIZE * TABLE_LINE_FACTOR,
        };
        let height = placement.text_height + pad.1 * 2.0;
        if placement.rows <= 1 {
            row_h[placement.row] = row_h[placement.row].max(height);
        } else {
            spanning.push(index);
        }
    }
    for index in spanning {
        let placement = &placements[index];
        let end = (placement.row + placement.rows).min(rows);
        if end <= placement.row {
            continue;
        }
        let used: f32 = row_h[placement.row..end].iter().sum();
        let missing = placement.text_height + pad.1 * 2.0 - used;
        if missing > 0.0 {
            row_h[end - 1] += missing;
        }
    }

    // 4) 棋盘类表格
    //
    // 象棋机器人的表是 10×10、非空格里 64 个是「按钮 + 自定义 emoji」的对象格。
    // 只按内容量行高会得到 48×24 的扁格子（棋子和按键挤成一条），拉成正方形又会让
    // 棋盘占满整屏、按钮显得很小；实际棋盘格是 64.5×42 px（≈1.54）
    // 所以这里把行高统一补到「棋盘列宽 ÷ 1.54」，既保持正方形观感又不喧宾夺主。
    let board_like = object_cells >= 8 && object_cells * 2 >= filled_cells.max(1);
    if board_like {
        let side = col_w.iter().fold(0.0f32, |acc, width| acc.max(*width));
        if side > 0.0 {
            let row = side / TABLE_BOARD_CELL_RATIO;
            row_h
                .iter_mut()
                .for_each(|height| *height = (*height).max(row));
        }
    }

    let total_w: f32 = col_w.iter().sum();
    let total_h: f32 = row_h.iter().sum();
    Some(TableLayout {
        placements,
        col_w,
        row_h,
        total_w,
        total_h,
    })
}

/// 跨列格不足时把差额均摊到所跨的列上。
fn grow_columns(widths: &mut [f32], column: usize, colspan: usize, required: f32) {
    let end = (column + colspan).min(widths.len());
    if end <= column {
        return;
    }
    let current: f32 = widths[column..end].iter().sum();
    if current >= required {
        return;
    }
    let growth = (required - current) / (end - column) as f32;
    for width in &mut widths[column..end] {
        *width += growth;
    }
}

/// 格子里只放了「对象」（自定义 emoji / 文内按钮），没有正文文字。
///
/// 象棋棋盘每个格子就是一个 `richTextButton` 包一个自定义 emoji；这类表格要按
/// 方格排版（见 `build_table_layout` 的 `board_like` 分支）。
fn is_object_only_text(text: &RichText) -> bool {
    fn walk(text: &RichText, found: &mut bool) -> bool {
        match text {
            RichText::Button(_) | RichText::CustomEmoji { .. } => {
                *found = true;
                true
            }
            RichText::Concat(items) => items.iter().all(|item| walk(item, found)),
            RichText::Plain(plain) => plain.trim().is_empty(),
            _ => false,
        }
    }
    let mut found = false;
    walk(text, &mut found) && found
}

/// 网格坐标 → 屏幕矩形。
fn cell_rect(origin: Pos2, layout: &TableLayout, placement: &Placement) -> Rect {
    let x0: f32 = origin.x + layout.col_w[..placement.col].iter().sum::<f32>();
    let y0: f32 = origin.y + layout.row_h[..placement.row].iter().sum::<f32>();
    let w: f32 = layout.col_w
        [placement.col..(placement.col + placement.cols).min(layout.col_w.len())]
        .iter()
        .sum();
    let h: f32 = layout.row_h
        [placement.row..(placement.row + placement.rows).min(layout.row_h.len())]
        .iter()
        .sum();
    Rect::from_min_size(pos2(x0, y0), Vec2::new(w, h))
}

/// 外圈四角的圆角（只给最外层角 4，内部格保持直角）。
fn cell_corner(layout: &TableLayout, placement: &Placement) -> CornerRadius {
    let (cols, rows) = (layout.col_w.len(), layout.row_h.len());
    let mut corner = CornerRadius::same(0);
    let radius = 4u8;
    if placement.row == 0 && placement.col == 0 {
        corner.nw = radius;
    }
    if placement.row == 0 && placement.col + placement.cols >= cols {
        corner.ne = radius;
    }
    if placement.row + placement.rows >= rows && placement.col == 0 {
        corner.sw = radius;
    }
    if placement.row + placement.rows >= rows && placement.col + placement.cols >= cols {
        corner.se = radius;
    }
    corner
}

/// 画表格网格：底色 → 折叠边框 → 单元格内容（inline 排版，保留行内样式 / 棋子按钮）。
fn draw_table_grid(ui: &mut Ui, table: &RichTable, layout: &TableLayout, pad: (f32, f32)) {
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(layout.total_w, layout.total_h), Sense::hover());
    let origin = rect.min;
    let header_fill = theme::table_header_fill();

    for placement in &layout.placements {
        let cell = &table.cells[placement.src_row][placement.src_cell];
        let cell_rect = cell_rect(origin, layout, placement);
        let corner = cell_corner(layout, placement);
        // 表头优先，其次隔行（0 基偶数行），其余透明。
        if cell.is_header {
            ui.painter().rect_filled(cell_rect, corner, header_fill);
        } else if table.is_striped && placement.row % 2 == 0 {
            ui.painter().rect_filled(cell_rect, corner, header_fill);
        }
    }

    if table.is_bordered {
        // 网格线必须用 `table_grid()` 而不是 `divider()`：表格线要压在**表头格底色**上，
        // 而表头底色 `blend(card_bg, text_primary, 0.10)` 与 `divider()` 只差 1 个色阶
        // （浅色 232 vs 231、深色 56 vs 57），画上去等于隐形——这就是「2 号表单上下
        // 分割线看不见」的原因：右列整列都是表头底，横线跨过去就消失了。
        let stroke = Stroke::new(1.0, theme::table_grid());
        // 折叠边框：只画内部边界 + 外框，避免相邻格重复描边变粗。
        let mut y = origin.y;
        for height in layout
            .row_h
            .iter()
            .take(layout.row_h.len().saturating_sub(1))
        {
            y += *height;
            ui.painter().line_segment(
                [pos2(origin.x, y), pos2(origin.x + layout.total_w, y)],
                stroke,
            );
        }
        let mut x = origin.x;
        for width in layout
            .col_w
            .iter()
            .take(layout.col_w.len().saturating_sub(1))
        {
            x += *width;
            ui.painter().line_segment(
                [pos2(x, origin.y), pos2(x, origin.y + layout.total_h)],
                stroke,
            );
        }
        ui.painter()
            .rect_stroke(rect, CornerRadius::same(4), stroke, StrokeKind::Inside);
    }

    for placement in &layout.placements {
        let cell = &table.cells[placement.src_row][placement.src_cell];
        let Some(text) = cell.text.as_ref() else {
            continue;
        };
        if text.is_empty() {
            continue;
        }
        let cell_rect = cell_rect(origin, layout, placement);
        let inner = Rect::from_min_max(
            pos2(cell_rect.left() + pad.0, cell_rect.top() + pad.1),
            pos2(cell_rect.right() - pad.0, cell_rect.bottom() - pad.1),
        );
        if inner.width() <= 1.0 {
            continue;
        }
        let height = placement.text_height.min(inner.height()).max(1.0);
        let top = match cell.valign {
            RichVAlign::Middle => inner.center().y - height * 0.5,
            RichVAlign::Bottom => inner.bottom() - height,
            RichVAlign::Top => inner.top(),
        };
        let align = match cell.align {
            RichAlign::Center => Align::Center,
            RichAlign::Right => Align::Max,
            RichAlign::Left | RichAlign::Stretch => Align::Min,
        };
        let text_rect =
            Rect::from_min_size(pos2(inner.left(), top), Vec2::new(inner.width(), height));
        // 用 new_child 而不是 scope_builder：单元格文本是绝对定位的「浮层」，
        // 不能反过来推动父 Ui 的光标（表格矩形已经整体 allocate 过）。
        let mut text_ui = ui.new_child(
            UiBuilder::new()
                .max_rect(text_rect)
                .layout(Layout::top_down(align)),
        );
        let mut opts = inline::TextOpts::body(inner.width()).with_size(TABLE_FONT_SIZE);
        opts.align = align;
        opts.meta_tail = false;
        opts.color = if cell.is_header {
            emphatic(theme::text_primary())
        } else {
            theme::text_primary()
        };
        // 表格格里的 `richTextButton` 是「嵌在文字里的按钮」（象棋棋子就是这种），
        // 没有底色 / 内边距，自定义 emoji 保持原色。
        let _ = inline::draw(&mut text_ui, text, &opts);
    }
}

// ───────────────────────────── 按钮行 ─────────────────────────────

/// 按钮行：每个按钮占一个 Grid 星号列（等宽）+ 4pt 列间距。
///
/// `align` 缺省（TDLib 的 `pageBlockButtonRow` 常常不带该字段）时按 **Stretch** 处理：
/// 一串小胶囊，而 里是「Flip Board / Undo」两等分 + 「Finish Game」整行。
fn button_row(ui: &mut Ui, buttons: &[InlineKeyboardButton], align: RichAlign, ctx: &BlockCtx) {
    if buttons.is_empty() {
        return;
    }
    let metrics = button_chip::Metrics::RICH;
    let gap = 4.0;
    let count = buttons.len();
    let natural: Vec<f32> = buttons
        .iter()
        .map(|button| {
            button_chip::LaidOut::new(
                ui.painter(),
                button,
                BUTTON_FONT_SIZE,
                ctx.width.max(24.0),
                metrics,
            )
            .size
            .x
        })
        .collect();
    let natural_total = natural.iter().sum::<f32>() + gap * (count.saturating_sub(1)) as f32;

    // 非拉伸行放不下：按行内键盘的行为换行（不压缩字号，超长标签加省略号）。
    if align != RichAlign::Stretch && natural_total > ctx.width + 0.5 {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for button in buttons {
                chip(ui, button, ctx);
            }
        });
        return;
    }

    let widths: Vec<f32> = if align == RichAlign::Stretch {
        let each = (ctx.width - gap * (count.saturating_sub(1)) as f32) / count as f32;
        vec![each.max(24.0); count]
    } else {
        natural
    };
    let offset = match align {
        RichAlign::Left | RichAlign::Stretch => 0.0,
        RichAlign::Center => ((ctx.width - natural_total) * 0.5).max(0.0),
        RichAlign::Right => (ctx.width - natural_total).max(0.0),
    };

    // 行高取所有按钮的最大高度（Grid 行是）。
    let height = buttons
        .iter()
        .zip(&widths)
        .map(|(button, width)| {
            button_chip::LaidOut::new(ui.painter(), button, BUTTON_FONT_SIZE, *width, metrics)
                .size
                .y
        })
        .fold(0.0f32, f32::max);

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        if offset > 0.0 {
            ui.add_space(offset);
        }
        for (button, width) in buttons.iter().zip(&widths) {
            let laid =
                button_chip::LaidOut::new(ui.painter(), button, BUTTON_FONT_SIZE, *width, metrics);
            let (rect, response) =
                ui.allocate_exact_size(Vec2::new(*width, height), Sense::click());
            laid.paint(ui, rect);
            click_button(ui, button, response, ctx);
        }
    });
}

/// 单个按钮 chip：底色 / 类型图标 / 自定义 emoji 统一走 [`button_chip`]，
/// 点击转成消息事件。
fn chip(ui: &mut Ui, button: &InlineKeyboardButton, ctx: &BlockCtx) {
    let available = ui.available_width().max(24.0);
    let laid = button_chip::LaidOut::new(
        ui.painter(),
        button,
        BUTTON_FONT_SIZE,
        available,
        button_chip::Metrics::RICH,
    );
    let (rect, response) = ui.allocate_exact_size(laid.size, Sense::click());
    laid.paint(ui, rect);
    click_button(ui, button, response, ctx);
}

/// 按钮点击 / hover：不可点按钮不响应（Disabled 视觉状态），
/// 其余发 [`crate::ui::pages::message::MessageUiEvent::InlineKeyboard`]。
fn click_button(
    ui: &mut Ui,
    button: &InlineKeyboardButton,
    response: egui::Response,
    ctx: &BlockCtx,
) {
    if button_chip::is_disabled(&button.kind) {
        return;
    }
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let response = match button_chip::tooltip(button) {
        Some(url) => response.on_hover_text(url),
        None => response,
    };
    if response.clicked() {
        super::super::emit_message_event(
            ui.ctx(),
            crate::ui::pages::message::MessageUiEvent::InlineKeyboard {
                message_id: ctx.msg.id,
                button: button.clone(),
            },
        );
    }
}

// ───────────────────────────── 元数据块 ─────────────────────────────

/// 作者 + 日期：`by {author} — {date}`，12pt 灰色。
///
/// 「by {0}」模板走 `ArticleByAuthor` 文案（zh 原文「作者：{0}」），
/// 日期用 [`civil_date`] 换算成 `YYYY-MM-DD`（不引 chrono）。
fn author_date(ui: &mut Ui, author: &RichText, publish_date: i32) {
    let author = author.plain();
    let date = civil_date(publish_date);
    let mut line = if author.trim().is_empty() {
        String::new()
    } else {
        let template = crate::i18n::tr_owned("own.ui.author_0");
        if template.contains("{0}") {
            template.replace("{0}", author.trim())
        } else {
            format!("{} {}", template, author.trim())
        }
    };
    if !date.is_empty() {
        if !line.is_empty() {
            line.push_str(" — ");
        }
        line.push_str(&date);
    }
    if line.trim().is_empty() {
        return;
    }
    ui.add(
        egui::Label::new(
            egui::RichText::new(line)
                .size(12.0)
                .color(theme::text_muted()),
        )
        .wrap(),
    );
}

/// 相关文章：小标题 + 每篇一行卡片（标题 1 行 + 描述/作者日期 2 行 + 右侧 36×36 缩略图），
/// 整行可点，点击打开原文。
fn related_articles(
    ui: &mut Ui,
    header: &RichText,
    articles: &[RichRelatedArticle],
    ctx: &BlockCtx,
) {
    if !header.is_empty() {
        let mut opts = inline::TextOpts::body(ctx.width).with_size(13.0);
        opts.color = emphatic(theme::text_primary());
        let _ = inline::draw(ui, header, &opts);
        ui.add_space(6.0);
    }
    for (index, article) in articles.iter().enumerate() {
        if index > 0 {
            ui.add_space(6.0);
        }
        related_article_card(ui, article, index, ctx);
    }
}

/// 单篇相关文章卡片。
fn related_article_card(ui: &mut Ui, article: &RichRelatedArticle, index: usize, ctx: &BlockCtx) {
    const THUMB: f32 = 36.0;
    const GAP: f32 = 8.0;
    let inner_width = (ctx.width - 16.0).max(40.0);
    let frame = egui::Frame::new()
        .fill(card_surface())
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(8, 8))
        .show(ui, |ui| {
            ui.set_width(inner_width);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let text_width = (inner_width - THUMB - GAP).max(20.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(text_width, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(text_width);
                        let title = if article.title.trim().is_empty() {
                            article.url.trim()
                        } else {
                            article.title.trim()
                        };
                        paint_plain(ui, title, 13.0, theme::text_primary(), 1);
                        ui.add_space(2.0);
                        let subtitle = if article.author.trim().is_empty() {
                            article.description.clone()
                        } else {
                            let date = civil_date(article.publish_date);
                            if date.is_empty() {
                                article.author.clone()
                            } else {
                                format!("{} — {}", article.author.trim(), date)
                            }
                        };
                        paint_plain(ui, &subtitle, 12.0, theme::text_muted(), 2);
                    },
                );
                ui.add_space(GAP);
                let (thumb_rect, _) = ui.allocate_exact_size(Vec2::splat(THUMB), Sense::hover());
                if let Some(photo) = article.photo.as_ref() {
                    crate::ui::pages::message::media_cache::paint(
                        ui,
                        thumb_rect,
                        photo.file_id,
                        photo.local_path.as_deref(),
                        Some(photo),
                        CornerRadius::same(12),
                        false,
                        Priority::Normal,
                    );
                }
            });
        });
    let response = ui.interact(
        frame.response.rect,
        ui.scope_id().with(("rich-article", ctx.key, index)),
        Sense::click(),
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if response.clicked() {
        open_url(ui, &article.url);
    }
}

/// 聊天链接卡：头像 + 标题 + `@username`，点击打开 `https://t.me/{username}`。
///
/// 头像走 [`crate::ui::components::avatars::paint`]：有 `ChatPhotoInfo` 就画真实照片，
/// 没有才退回渐变 + 首字母。
fn chat_link(
    ui: &mut Ui,
    title: &str,
    photo: Option<&crate::store::models::AvatarPhoto>,
    username: &str,
    ctx: &BlockCtx,
) {
    let inner_width = (ctx.width - 20.0).max(40.0);
    let frame = egui::Frame::new()
        .fill(card_surface())
        .stroke(Stroke::new(1.0, theme::divider()))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(inner_width);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let (avatar_rect, _) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::hover());
                crate::ui::components::avatars::paint_account(
                    ui,
                    avatar_rect,
                    title,
                    theme::avatar_color_index(title) as u8,
                    photo,
                    false,
                    100,
                    false,
                    Priority::Low,
                );
                ui.add_space(8.0);
                let text_width = (inner_width - 36.0 - 8.0).max(20.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(text_width, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(text_width);
                        paint_plain(ui, title, 13.5, theme::text_primary(), 1);
                        if !username.trim().is_empty() {
                            ui.add_space(2.0);
                            paint_plain(
                                ui,
                                &format!("@{}", username.trim()),
                                12.0,
                                theme::text_muted(),
                                1,
                            );
                        }
                    },
                );
            });
        });
    let response = ui.interact(
        frame.response.rect,
        ui.scope_id().with(("rich-chat-link", ctx.key)),
        Sense::click(),
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if response.clicked() && !username.trim().is_empty() {
        open_url(ui, &format!("https://t.me/{}", username.trim()));
    }
}

/// 内嵌网页：egui 没有 WebView，降级成「链接卡片」（标题 = url，点击打开系统浏览器）。
fn embedded(ui: &mut Ui, url: &str, caption: &crate::store::rich::RichCaption, ctx: &BlockCtx) {
    let inner_width = (ctx.width - 20.0).max(40.0);
    let title = if url.trim().is_empty() {
        crate::i18n::tr_owned("own.ui.web_page")
    } else {
        url.trim().to_owned()
    };
    let frame = egui::Frame::new()
        .fill(card_surface())
        .stroke(Stroke::new(1.0, theme::divider()))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(inner_width);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                icons::paint(ui, Icon::Globe, icon_rect, theme::brand());
                ui.add_space(6.0);
                paint_plain(ui, &title, 12.5, theme::brand(), 1);
            });
        });
    let response = ui.interact(
        frame.response.rect,
        ui.scope_id().with(("rich-embedded", ctx.key)),
        Sense::click(),
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if response.clicked() {
        open_url(ui, url);
    }
    super::draw_caption(ui, caption, ctx);
}

/// 内嵌帖子：卡片（作者 + 日期 + 递归子块），头行可点打开原帖。
///
/// 头行单独做点击区（不做整卡点击）：子块里可能还有链接 / 按钮，整卡点击会抢走它们。
/// `embedded_post` 的参数（参数较多，收进结构体）。
struct EmbeddedPostArgs<'a, 'b> {
    ui: &'a mut Ui,
    url: &'a str,
    author: &'a str,
    author_photo: Option<&'a crate::store::models::AvatarPhoto>,
    date: i32,
    blocks: &'a [RichBlock],
    caption: &'a crate::store::rich::RichCaption,
    ctx: &'a BlockCtx<'b>,
}

fn embedded_post(args: EmbeddedPostArgs<'_, '_>) {
    let EmbeddedPostArgs {
        ui,
        url,
        author,
        author_photo: _author_photo,
        date,
        blocks,
        caption,
        ctx,
    } = args;
    let inner_width = (ctx.width - 20.0).max(40.0);
    let mut header_rect = Rect::NOTHING;
    egui::Frame::new()
        .fill(card_surface())
        .stroke(Stroke::new(1.0, theme::divider()))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(inner_width);
            let head_start = ui.cursor().min;
            let date = civil_date(date);
            let head = if date.is_empty() {
                author.to_owned()
            } else if author.trim().is_empty() {
                date
            } else {
                format!("{} — {}", author.trim(), date)
            };
            let head_height = paint_plain(ui, &head, 12.0, theme::text_muted(), 1)
                .y
                .max(16.0);
            header_rect = Rect::from_min_size(head_start, Vec2::new(inner_width, head_height));
            ui.add_space(4.0);
            let inner_ctx = BlockCtx {
                width: inner_width,
                ..*ctx
            };
            super::draw_blocks(ui, blocks, &inner_ctx, false);
        });
    if header_rect.is_positive() {
        let response = ui.interact(
            header_rect,
            ui.scope_id().with(("rich-embedded-post", ctx.key)),
            Sense::click(),
        );
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if response.clicked() {
            open_url(ui, url);
        }
    }
    super::draw_caption(ui, caption, ctx);
}
