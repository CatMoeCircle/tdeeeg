//! 按钮 chip 的统一实现：富文本按钮行（`pageBlockButtonRow`）、文内按钮
//! （`richTextButton`）与普通内联键盘（`replyMarkupInlineKeyboard`）共用。
//!
//! 三段内容：
//! - 按钮前置的自定义 emoji（`icon_custom_emoji_id`）；
//! - 标签：富文本按钮的标签是 `RichText`，可以混排**自定义 emoji 实体**；
//! - 右侧 12pt 的类型图标（URL → 右上箭头、复制 → 复制图标、Web App →
//!   窗口图标…），由 `InlineKeyboardButtonType` 决定。
//!
//! 「配色 / 图标 / emoji 实体 / 省略号」都收在同一个实现里，调用方只负责几何
//! （圆角、内边距、对齐）。
//!
//! # 配色
//!
//! | style | 背景 | 前景 |
//! |---|---|---|
//! | `buttonStylePrimary` | 主题色实心 | `#FFFFFF` |
//! | `buttonStyleDanger` | `#40FF3B30`（红 25% 底） | `#FF3B30` |
//! | `buttonStyleSuccess` | `#401EA641`（绿 25% 底） | `#1EA641` |
//! | `buttonStyleLink` | 透明 | 链接色 |
//! | 默认 / 其它 | 主题色 12.5% 底 | 主题色文字 |
//!
//! **只有 Primary 是实心**，Danger / Success 是「淡底 + 同色文字」。

use eframe::egui::{self, Color32, FontId, Pos2, Rect, Ui, Vec2};

use crate::store::models::{ButtonLabel, InlineKeyboardButton};
use crate::theme;
use crate::ui::components::sticker;
use crate::ui::components::tgico::{self, Symbol};

/// 标签里自定义 emoji 的边长系数（正文 14pt → 20px，与 `inline.rs::EMOJI_SCALE` 一致）。
pub const EMOJI_SCALE: f32 = 1.4;
/// 图标与标签之间（视觉上约 2pt）。
pub const GLYPH_GAP: f32 = 2.0;
/// 右侧类型图标的字号：与标签的 14pt SemiBold **不同号**——
/// 图标比文字小一档，跟着标签字号走会显得又大又粗。
pub const GLYPH_SIZE: f32 = 12.0;
/// 前置 emoji 图标与标签之间的缝（一半）。
pub const LEADING_GAP: f32 = 4.0;

/// 标签排版时的占位颜色。
///
/// 颜色必须**画的时候**才给：galley 在 `layout_no_wrap` 时就把颜色烘进字形了，
/// 用具体色（比如白色）排版再 `painter.galley(..., tint)` 是无效的——这正是
/// 「淡底按钮上的白字」的成因。和 `ui/toast.rs` 卡片文字同一个约定。
const LABEL_COLOR: Color32 = Color32::PLACEHOLDER;

// ───────────────────────────── 配色 ─────────────────────────────

/// 一个 chip 的前景 / 背景。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    /// 背景（可能是半透明，压在气泡底色上）。
    pub fill: Color32,
    /// 文字 / 图标颜色。
    pub text: Color32,
}

/// 主题色文字
pub fn accent_text() -> Color32 {
    if theme::is_dark() {
        theme::blend(theme::brand(), Color32::WHITE, 0.22)
    } else {
        theme::blend(theme::brand(), Color32::BLACK, 0.08)
    }
}

/// 语义色文字在深色底上提亮一档，避免红 / 绿发暗。
fn tinted_text(base: Color32) -> Color32 {
    if theme::is_dark() {
        theme::blend(base, Color32::WHITE, 0.18)
    } else {
        base
    }
}

/// 半透明色（保留 RGB，只换 alpha）。
fn alpha(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

/// `buttonStyle*` → chip 配色。未知 / 空字符串按默认（淡主题色）处理。
///
/// `dimmed` 用于 `inlineKeyboardButtonTypeDisabled`：Disabled 视觉状态把整块
/// 内容压到 60% 不透明度。
pub fn palette(style: &str, dimmed: bool) -> Palette {
    let base = match style {
        "buttonStylePrimary" => Palette {
            fill: theme::brand(),
            text: theme::on_brand(),
        },
        "buttonStyleDanger" => Palette {
            fill: alpha(theme::error(), 0x40),
            text: tinted_text(theme::error()),
        },
        "buttonStyleSuccess" => Palette {
            fill: alpha(theme::ONLINE_GREEN, 0x40),
            text: tinted_text(theme::ONLINE_GREEN),
        },
        // 链接样式：是「透明底 + 链接色
        // + 无内边距无圆角」，调用方按 `palette.fill == TRANSPARENT` 跳过底色绘制。
        "buttonStyleLink" => Palette {
            fill: Color32::TRANSPARENT,
            text: theme::brand(),
        },
        _ => Palette {
            fill: alpha(theme::brand(), 0x20),
            text: accent_text(),
        },
    };
    if dimmed {
        Palette {
            fill: base.fill.gamma_multiply(0.6),
            text: base.text.gamma_multiply(0.6),
        }
    } else {
        base
    }
}

///
/// 复制按钮是实心双页，不是描边图标。`inlineButton`（富文本）
/// 与 `inlineKeyboardButton`（内联键盘）共用同一套类型枚举，所以只按 `kind` 判断。
pub fn type_glyph(kind: &str) -> Option<Symbol> {
    Some(match kind {
        "inlineKeyboardButtonTypeUrl" | "inlineKeyboardButtonTypeLoginUrl" => Symbol::ArrowUpRight,
        "inlineKeyboardButtonTypeWebApp" => Symbol::Window,
        "inlineKeyboardButtonTypeCopyText" => Symbol::Copy,
        "inlineKeyboardButtonTypeSwitchInline" => Symbol::Share,
        "inlineKeyboardButtonTypeUser" => Symbol::PersonCircle,
        "inlineKeyboardButtonTypeSuggestionApprove" => Symbol::CheckmarkCircle,
        "inlineKeyboardButtonTypeSuggestionDecline" => Symbol::DismissCircle,
        "inlineKeyboardButtonTypeSuggestionEdit" => Symbol::Edit,
        // buy / callback / game 没有类型图标。
        _ => return None,
    })
}

/// 按钮是否不可点（`inlineKeyboardButtonTypeDisabled` → 整体压暗）。
pub fn is_disabled(kind: &str) -> bool {
    kind == "inlineKeyboardButtonTypeDisabled"
}

/// 鼠标悬停提示：URL 类按钮显示完整链接。
pub fn tooltip(button: &InlineKeyboardButton) -> Option<&str> {
    match button.kind.as_str() {
        "inlineKeyboardButtonTypeUrl"
        | "inlineKeyboardButtonTypeLoginUrl"
        | "inlineKeyboardButtonTypeWebApp" => button.url.as_deref(),
        _ => None,
    }
}

// ───────────────────────────── 标签 ─────────────────────────────

/// 标签的一个排版片段：一段文字（已排好的 galley）或一个自定义 emoji。
#[derive(Debug, Clone)]
pub struct Piece {
    /// 文字片段（`None` = 这一片是 emoji）。
    pub galley: Option<std::sync::Arc<egui::Galley>>,
    /// 自定义 emoji 的 id（`None` = 这一片是文字）。
    pub emoji: Option<i64>,
    pub width: f32,
    pub height: f32,
}

/// 排好版、可直接绘制的按钮标签。
#[derive(Debug, Clone, Default)]
pub struct Label {
    pub pieces: Vec<Piece>,
    pub width: f32,
    pub height: f32,
}

/// 标签原子：一个字 / 一个自定义 emoji（省略号裁剪按原子回溯）。
#[derive(Debug, Clone, Copy)]
enum Atom {
    Ch(char),
    Emoji(i64),
}

/// 取按钮的标签分段：`label` 为空（老数据 / 单测构造）时退回 `text` 一段纯文本。
fn segments(button: &InlineKeyboardButton) -> Vec<ButtonLabel> {
    if button.label.is_empty() {
        if button.text.is_empty() {
            Vec::new()
        } else {
            vec![ButtonLabel::Text(button.text.clone())]
        }
    } else {
        // 换行在按钮标签里不合法：是 `text.Replace('\n', ' ')`。
        button
            .label
            .iter()
            .map(|piece| match piece {
                ButtonLabel::Text(text) => ButtonLabel::Text(text.replace(['\n', '\r'], " ")),
                other => other.clone(),
            })
            .collect()
    }
}

impl Label {
    /// 排一段按钮标签：优先整段排版（保留 kerning），放不下再按原子裁剪加省略号。
    ///
    /// `max_w` 是标签可用的最大宽度（已扣掉内边距 / 图标），最小不低于一个字号。
    pub fn measure(
        painter: &egui::Painter,
        segments: &[ButtonLabel],
        size: f32,
        max_w: f32,
    ) -> Self {
        let size = if size.is_finite() && size >= 6.0 {
            size.min(64.0)
        } else {
            12.0
        };
        let max_w = if max_w.is_finite() {
            max_w.max(size)
        } else {
            size
        };
        let font = FontId::proportional(size);

        // 1. 整段排版：宽度合适就直接用（不做逐字累加，保留 kerning）。
        let mut whole: Vec<Piece> = Vec::new();
        for segment in segments {
            match segment {
                ButtonLabel::Text(text) => {
                    if text.is_empty() {
                        continue;
                    }
                    let galley = painter.layout_no_wrap(text.clone(), font.clone(), LABEL_COLOR);
                    let (width, height) = (galley.size().x.max(0.0), galley.size().y.max(1.0));
                    if width <= 0.0 {
                        continue;
                    }
                    whole.push(Piece {
                        galley: Some(galley),
                        emoji: None,
                        width,
                        height,
                    });
                }
                ButtonLabel::CustomEmoji { id, .. } => {
                    let side = (size * EMOJI_SCALE).max(8.0);
                    whole.push(Piece {
                        galley: None,
                        emoji: (*id > 0).then_some(*id),
                        width: side,
                        // 行高按文字片段算：emoji 视觉上略大于字，但不该把行撑高，
                        // 否则它相对文字会「偏上」（画的时候是垂直居中的）。
                        height: size * 1.2,
                    });
                }
            }
        }
        let total: f32 = whole.iter().map(|piece| piece.width).sum();
        if total <= max_w || whole.is_empty() {
            let height = whole
                .iter()
                .fold(size * 1.2, |acc: f32, piece| acc.max(piece.height));
            return Self {
                pieces: whole,
                width: total.min(max_w.max(0.0)),
                height,
            };
        }

        // 2. 放不下：按原子裁剪（逐字量宽，代价只出现在超长标签上）。
        let mut atoms: Vec<(Atom, f32)> = Vec::new();
        for segment in segments {
            match segment {
                ButtonLabel::Text(text) => {
                    for ch in text.chars() {
                        let width = painter
                            .layout_no_wrap(ch.to_string(), font.clone(), LABEL_COLOR)
                            .size()
                            .x;
                        atoms.push((Atom::Ch(ch), width.max(0.0)));
                    }
                }
                ButtonLabel::CustomEmoji { id, .. } => {
                    let side = (size * EMOJI_SCALE).max(8.0);
                    if *id > 0 {
                        atoms.push((Atom::Emoji(*id), side));
                    }
                }
            }
        }
        let ellipsis = painter.layout_no_wrap("…".to_owned(), font.clone(), LABEL_COLOR);
        let ellipsis_w = ellipsis.size().x.max(0.0);
        let mut keep = atoms.len();
        let mut width: f32 = atoms.iter().map(|(_, width)| *width).sum();
        while keep > 0 && width + ellipsis_w > max_w {
            keep -= 1;
            width -= atoms[keep].1;
        }
        atoms.truncate(keep);

        // 3. 原子 → 片段（相邻文字合并成一段 galley）。
        let mut pieces: Vec<Piece> = Vec::new();
        let mut run = String::new();
        let flush = |run: &mut String, pieces: &mut Vec<Piece>| {
            if run.is_empty() {
                return;
            }
            let galley = painter.layout_no_wrap(std::mem::take(run), font.clone(), LABEL_COLOR);
            let (width, height) = (galley.size().x.max(0.0), galley.size().y.max(1.0));
            pieces.push(Piece {
                galley: Some(galley),
                emoji: None,
                width,
                height,
            });
        };
        for (atom, _) in &atoms {
            match atom {
                Atom::Ch(ch) => run.push(*ch),
                Atom::Emoji(id) => {
                    flush(&mut run, &mut pieces);
                    let side = (size * EMOJI_SCALE).max(8.0);
                    pieces.push(Piece {
                        galley: None,
                        emoji: Some(*id),
                        width: side,
                        height: size * 1.2,
                    });
                }
            }
        }
        flush(&mut run, &mut pieces);
        pieces.push(Piece {
            galley: Some(ellipsis.clone()),
            emoji: None,
            width: ellipsis_w,
            height: ellipsis.size().y.max(1.0),
        });
        let width: f32 = pieces.iter().map(|piece| piece.width).sum();
        let height = pieces
            .iter()
            .fold(size * 1.2, |acc: f32, piece| acc.max(piece.height));
        Self {
            pieces,
            width,
            height,
        }
    }

    /// 从左往右画（每片在自己的盒子里垂直居中）。
    ///
    /// 未缓存的自定义 emoji 画**共享骨架**（`sticker::paint_placeholder`），并把 id 登记进
    /// `emoji::take_missing_custom_emojis`，由 App 下一帧去下载——绝不退化回替代文本字形。
    pub fn paint(&self, ui: &Ui, left: f32, center_y: f32, color: Color32) {
        let mut x = left;
        for piece in &self.pieces {
            if let Some(galley) = &piece.galley {
                let y = center_y - galley.size().y * 0.5;
                ui.painter().galley(Pos2::new(x, y), galley.clone(), color);
            } else if let Some(id) = piece.emoji {
                let rect = Rect::from_center_size(
                    Pos2::new(x + piece.width * 0.5, center_y),
                    Vec2::splat(piece.width.min(piece.height)),
                );
                let painted = crate::ui::components::emoji::paint_cached(ui, id, rect);
                if !painted {
                    sticker::paint_placeholder(ui, rect, None);
                }
            }
            x += piece.width;
        }
    }
}

// ───────────────────────────── 整个 chip 的内容 ─────────────────────────────

/// 一个按钮 chip 的内容布局（前置 emoji + 标签 + 右侧类型图标），不含底色内边距。
#[derive(Debug, Clone, Default)]
pub struct Chip {
    /// 前置自定义 emoji（`icon_custom_emoji_id`）。
    pub leading: Option<i64>,
    pub leading_w: f32,
    pub label: Label,
    /// 右侧类型图标。
    pub glyph: Option<Symbol>,
    pub glyph_w: f32,
    pub width: f32,
    pub height: f32,
}

impl Chip {
    /// 排一个按钮；`max_w` 是内容可用宽度（内边距外面那圈），超出时标签加省略号。
    pub fn measure(
        painter: &egui::Painter,
        button: &InlineKeyboardButton,
        size: f32,
        max_w: f32,
    ) -> Self {
        let size = if size.is_finite() && size >= 6.0 {
            size.min(64.0)
        } else {
            12.0
        };
        let glyph = type_glyph(&button.kind);
        let glyph_w = if glyph.is_some() {
            GLYPH_SIZE + GLYPH_GAP
        } else {
            0.0
        };
        let leading = (button.icon_custom_emoji_id > 0).then_some(button.icon_custom_emoji_id);
        let leading_w = if leading.is_some() {
            (size * EMOJI_SCALE).max(8.0) + LEADING_GAP
        } else {
            0.0
        };
        let label_max = (max_w - glyph_w - leading_w).max(size);
        let segments = segments(button);
        let label = Label::measure(painter, &segments, size, label_max);
        let height = label.height.max(size * 1.2);
        Self {
            leading,
            leading_w,
            width: leading_w + label.width + glyph_w,
            label,
            glyph,
            glyph_w,
            height,
        }
    }

    /// 画内容（居中于 `center_y`，从 `left` 起），返回内容宽度。
    pub fn paint(&self, ui: &Ui, left: f32, center_y: f32, palette: &Palette) {
        let mut x = left;
        if let Some(id) = self.leading {
            let side = (self.leading_w - LEADING_GAP).max(8.0);
            let rect =
                Rect::from_center_size(Pos2::new(x + side * 0.5, center_y), Vec2::splat(side));
            let painted = crate::ui::components::emoji::paint_cached(ui, id, rect);
            if !painted {
                sticker::paint_placeholder(ui, rect, None);
            }
            x += self.leading_w;
        }
        self.label.paint(ui, x, center_y, palette.text);
        x += self.label.width;
        if let Some(icon) = self.glyph {
            let side = GLYPH_SIZE;
            // 图标前留 `GLYPH_GAP`，否则会压在最后一个字上。
            let rect = Rect::from_center_size(
                Pos2::new(x + GLYPH_GAP + side * 0.5, center_y),
                Vec2::splat(side),
            );
            tgico::paint_symbol(ui, icon, rect, palette.text);
        }
    }
}

// ───────────────────────────── 便捷入口 ─────────────────────────────

/// 按钮 chip 的几何（圆角 / 内边距）：富文本与内联键盘各用一套。
#[derive(Debug, Clone, Copy)]
pub struct Metrics {
    pub radius: u8,
    pub pad_x: f32,
    pub pad_y: f32,
    /// 内联键盘保持内容高度）。
    pub min_height: f32,
}

impl Metrics {
    /// 富文本按钮（`pageBlockButtonRow` / `richTextButton`）：圆角 16。
    ///
    /// 内边距 8×0、高度 20pt、字号 14（文内圆角 10；按钮行圆角 16）。
    pub const RICH: Self = Self {
        radius: 16,
        pad_x: 8.0,
        // 按钮行比 20 高一档：按钮块约 29pt，
        // 和棋盘格行高（42pt）几乎齐平，20pt 的胶囊在棋盘旁会显小。
        pad_y: 2.0,
        min_height: 24.0,
    };
    /// 文内按钮（`richTextButton`）：圆角 10。
    pub const INLINE: Self = Self {
        radius: 10,
        pad_x: 8.0,
        pad_y: 0.0,
        min_height: 20.0,
    };
    /// `buttonStyleLink`：链接样式的按钮：
    /// 是「透明底 + 无内边距 + 无圆角」，用于表格格里当按钮的 emoji（象棋棋子）。
    pub const PLAIN: Self = Self {
        radius: 0,
        pad_x: 0.0,
        pad_y: 0.0,
        min_height: 0.0,
    };
    /// 按按钮样式解析几何：`buttonStyleLink` 是无内边距、无圆角的行内链接。
    pub fn for_style(self, style: &str) -> Self {
        if style == "buttonStyleLink" {
            Self {
                radius: 0,
                pad_x: 0.0,
                pad_y: 0.0,
                ..self
            }
        } else {
            self
        }
    }
}

/// 一个按钮排好版后的整块内容（含内边距的尺寸）。
#[derive(Debug, Clone)]
pub struct LaidOut {
    pub chip: Chip,
    pub palette: Palette,
    pub size: Vec2,
    /// 按样式解析后的几何（`buttonStyleLink` 会被压成 `PLAIN`）。
    pub metrics: Metrics,
}

impl LaidOut {
    /// 按可用宽度排一个按钮（`max_w` = chip 外框可用宽度）。
    pub fn new(
        painter: &egui::Painter,
        button: &InlineKeyboardButton,
        text_size: f32,
        max_w: f32,
        metrics: Metrics,
    ) -> Self {
        let metrics = metrics.for_style(&button.style);
        let inner_max = (max_w - metrics.pad_x * 2.0).max(text_size);
        let chip = Chip::measure(painter, button, text_size, inner_max);
        let dimmed = is_disabled(&button.kind);
        let height = chip.height.max(metrics.min_height);
        Self {
            size: Vec2::new(
                chip.width + metrics.pad_x * 2.0,
                height + metrics.pad_y * 2.0,
            ),
            palette: palette(&button.style, dimmed),
            chip,
            metrics,
        }
    }

    /// 在给定矩形里画底色 + 内容（内容水平居中）。
    pub fn paint(&self, ui: &Ui, rect: Rect) {
        let metrics = self.metrics;
        if self.palette.fill != Color32::TRANSPARENT {
            ui.painter().rect_filled(
                rect,
                egui::CornerRadius::same(metrics.radius),
                self.palette.fill,
            );
        }
        let content_w = self
            .chip
            .width
            .min((rect.width() - metrics.pad_x * 2.0).max(0.0));
        let left = rect.center().x - content_w * 0.5;
        self.chip.paint(ui, left, rect.center().y, &self.palette);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn button(style: &str, kind: &str, text: &str) -> InlineKeyboardButton {
        InlineKeyboardButton {
            text: text.to_owned(),
            label: vec![ButtonLabel::Text(text.to_owned())],
            style: style.to_owned(),
            kind: kind.to_owned(),
            ..Default::default()
        }
    }

    /// 只有 Primary 是实心；Danger / Success 是「淡底 + 同色文字」（规则）。
    #[test]
    fn only_primary_is_filled() {
        let primary = palette("buttonStylePrimary", false);
        assert_eq!(primary.fill.a(), 255, "Primary 应是不透明实心");
        assert_eq!(primary.text, theme::on_brand());

        for style in ["buttonStyleDanger", "buttonStyleSuccess"] {
            let palette = palette(style, false);
            assert!(
                palette.fill.a() < 255 && palette.fill.a() > 0,
                "{style} 应该是半透明淡底，实际 alpha {}",
                palette.fill.a()
            );
            assert_ne!(palette.text, theme::on_brand(), "{style} 文字应是语义色");
        }
    }

    /// 类型图标按 `InlineKeyboardButtonType` 分派，callback 等没有图标。
    #[test]
    fn type_glyph_matches_button_kind() {
        assert_eq!(
            type_glyph("inlineKeyboardButtonTypeUrl"),
            Some(Symbol::ArrowUpRight)
        );
        assert_eq!(
            type_glyph("inlineKeyboardButtonTypeCopyText"),
            Some(Symbol::Copy)
        );
        assert_eq!(
            type_glyph("inlineKeyboardButtonTypeWebApp"),
            Some(Symbol::Window)
        );
        assert_eq!(type_glyph("inlineKeyboardButtonTypeCallback"), None);
        assert_eq!(type_glyph("inlineKeyboardButtonTypeDisabled"), None);
    }

    /// `buttonStyleLink` =：无内边距、无圆角。
    #[test]
    fn link_style_has_no_padding() {
        let link = Metrics::RICH.for_style("buttonStyleLink");
        assert_eq!(link.pad_x, 0.0);
        assert_eq!(link.pad_y, 0.0);
        assert_eq!(link.radius, 0);

        // 普通按钮：左右内边距 8。
        let default = Metrics::RICH.for_style("buttonStyleDefault");
        assert_eq!(default.pad_x, 8.0);
        assert_eq!(default.min_height, 24.0);
    }

    /// 自定义 emoji 标签必须是**独立的 emoji 片段**（不是替代文本字形）。
    #[test]
    fn custom_emoji_label_becomes_emoji_piece() {
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let painter = ui.painter().clone();
            let mut button = button(
                "buttonStyleDefault",
                "inlineKeyboardButtonTypeCopyText",
                "emoji👀",
            );
            button.label = vec![
                ButtonLabel::Text("emoji".to_owned()),
                ButtonLabel::CustomEmoji {
                    id: 6_321_186_876_019_443_897,
                    alt: "👀".to_owned(),
                },
            ];
            let chip = Chip::measure(&painter, &button, 12.0, 400.0);
            // 前置没有 icon、右侧有复制图标。
            assert!(chip.leading.is_none());
            assert_eq!(chip.glyph, Some(Symbol::Copy));
            // 标签 = 文字片段 + emoji 片段（emoji 片段宽度 = 12 × 1.4）。
            assert_eq!(chip.label.pieces.len(), 2);
            assert!(chip.label.pieces[0].galley.is_some());
            assert_eq!(chip.label.pieces[1].emoji, Some(6_321_186_876_019_443_897));
            assert!(chip.label.pieces[1].width >= 16.0);
        });
        out.textures_delta.clear();
    }

    /// 超长标签要裁到「…」，且不会超过可用宽度。
    #[test]
    fn long_label_is_elided() {
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let painter = ui.painter().clone();
            let button = button(
                "buttonStyleDefault",
                "inlineKeyboardButtonTypeCallback",
                "一个非常非常非常长的按钮标签",
            );
            let chip = Chip::measure(&painter, &button, 12.0, 80.0);
            assert!(chip.width <= 80.5, "chip 宽度 {} 超出可用 80", chip.width);
            let last = chip.label.pieces.last().expect("应有标签片段");
            let text = last.galley.as_ref().map(|galley| galley.text().to_owned());
            assert!(
                text.as_deref().is_some_and(|text| text.ends_with('…')),
                "省略号没加上：{text:?}"
            );
        });
        out.textures_delta.clear();
    }

    /// `icon_custom_emoji_id` 前置 emoji 要占位并画骨架（未缓存时）。
    #[test]
    fn leading_custom_emoji_takes_space() {
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let painter = ui.painter().clone();
            let plain = button(
                "buttonStyleDefault",
                "inlineKeyboardButtonTypeCallback",
                "按钮",
            );
            let with_icon = InlineKeyboardButton {
                icon_custom_emoji_id: 5_369_526_409_816_865_454,
                ..plain.clone()
            };
            let a = Chip::measure(&painter, &plain, 12.0, 400.0);
            let b = Chip::measure(&painter, &with_icon, 12.0, 400.0);
            assert!(b.leading.is_some());
            assert!(
                b.width > a.width,
                "带前置 emoji 应更宽：{} vs {}",
                b.width,
                a.width
            );
        });
        out.textures_delta.clear();
    }

    /// 未缓存的自定义 emoji 必须登记下载 + 画骨架，**绝不能**退化回替代文本字形。
    ///
    /// 自定义 emoji 变成了 `alternative_text` 的普通字符，由正文 galley 画出来。
    #[test]
    fn uncached_custom_emoji_paints_skeleton_and_requests_download() {
        // 全局 thread-local 队列：先清空，避免别的测试残留干扰断言。
        let _ = crate::ui::components::emoji::take_missing_custom_emojis();
        const ID: i64 = 6_321_186_876_019_443_897;
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let painter = ui.painter().clone();
            let button = InlineKeyboardButton {
                text: String::new(),
                label: vec![ButtonLabel::CustomEmoji {
                    id: ID,
                    alt: "👀".to_owned(),
                }],
                ..Default::default()
            };
            let laid = LaidOut::new(&painter, &button, 12.0, 400.0, Metrics::RICH);
            // 标签里只有一个 emoji 片段、没有 galley（替代文本不参与排版）。
            assert_eq!(laid.chip.label.pieces.len(), 1);
            assert!(laid.chip.label.pieces[0].galley.is_none());
            assert_eq!(laid.chip.label.pieces[0].emoji, Some(ID));
            // 真画一遍：未缓存 → 骨架，并登记 missing。
            let (rect, _) = ui.allocate_exact_size(laid.size, egui::Sense::hover());
            laid.paint(ui, rect);
        });
        out.textures_delta.clear();
        let missing = crate::ui::components::emoji::take_missing_custom_emojis();
        assert!(
            missing.contains(&ID),
            "未缓存的自定义 emoji 应登记下载，实际 {missing:?}"
        );
    }
}
