//! Telegram 图标字体 tgico（src/assets/tgico.ttf，随上游仓库 GPL-3.0，字体单列许可未确认；见 THIRD_PARTY.md）。
//!
//! 用 CSS 类（`.tgico-xxx::before { content: "\\eXXX" }`）按码点显示字形
//! 这里用同一份 TTF 注册成 egui 字体族 `tgico`，按图标名查到码点后直接画文字。
//! 码点表由 scripts/gen-tgico.mjs 生成。

use eframe::egui::{Color32, FontFamily, FontId, Pos2, Rect, Ui};

include!("tgico_data.rs");

/// egui 字体族名（theme::install_system_font 注册）。
pub const FAMILY: &str = "tgico";

/// 符号字体族名。
///
/// 与 [`FAMILY`] 是两套字体：tgico.ttf 只有**描边**图标，
/// 的按钮类型图标（`Icons.CopyFilled16` 等）在 `Telegram.ttf` 里是**实心**字形，
/// 码点还对不上（同码点在 tgico.ttf 里是别的图案）。两者分开注册，谁都不污染谁。
pub const SYMBOL_FAMILY: &str = "telegram-symbols";

/// 字体数据（运行时从 assets/fonts/tgico.ttf 读，见 src/assets.rs）。
pub fn font_bytes() -> &'static [u8] {
    crate::assets::bytes("assets/fonts/tgico.ttf")
}

/// 在 rect 里画一个 tgico 图标（类名，去掉 tgico- 前缀，例如 "premium-lock"）。
pub fn paint(ui: &Ui, name: &str, rect: Rect, color: Color32) {
    let Some(cp) = codepoint(name) else { return };
    let Some(ch) = char::from_u32(cp) else { return };
    paint_glyph(ui, ch, FAMILY, rect, color);
}

/// 按钮类型图标：Telegram.ttf 里的**实心**字形。
///
/// 字体用
/// 语义见 [crate::ui::pages::message::button_chip]。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Symbol {
    /// `Icons.ArrowUpRightFilled16`：URL / Login URL 按钮。
    ArrowUpRight,
    /// `Icons.CopyFilled16`：复制按钮。
    Copy,
    /// `Icons.WindowFilled16`：Web App 按钮。
    Window,
    /// `Icons.ShareFilled`：`switch_inline` 按钮。
    Share,
    /// `Icons.PersonCircleFilled16`：用户按钮。
    PersonCircle,
    /// `Icons.CheckmarkCircleFilled`：接受类建议按钮。
    CheckmarkCircle,
    /// `Icons.DismissCircleFilled`：拒绝类建议按钮。
    DismissCircle,
    /// `Icons.EditFilled`：编辑类建议按钮。
    Edit,
    /// `Icons.QuoteBlockOpenFilled16`：PullQuote 左侧引号。
    QuoteOpen,
    /// `Icons.QuoteBlockFilled16`：PullQuote 右侧引号。
    QuoteClose,
}

impl Symbol {
    /// 字形码点（完全相）。
    pub fn codepoint(self) -> u32 {
        match self {
            Self::ArrowUpRight => 0xE9B7,
            Self::Copy => 0xEA97,
            Self::Window => 0xEAC5,
            Self::Share => 0xE914,
            Self::PersonCircle => 0xEA26,
            Self::CheckmarkCircle => 0xEACC,
            Self::DismissCircle => 0xEACD,
            Self::Edit => 0xEA55,
            Self::QuoteOpen => 0xEB19,
            Self::QuoteClose => 0xEA01,
        }
    }
}

/// 画一个 实心符号图标。
pub fn paint_symbol(ui: &Ui, symbol: Symbol, rect: Rect, color: Color32) {
    let Some(ch) = char::from_u32(symbol.codepoint()) else {
        return;
    };
    paint_glyph(ui, ch, SYMBOL_FAMILY, rect, color);
}

/// 按码点直接画 `telegram.ttf` 里的字形（文件夹图标等，见 `data::folder_icons`）。
pub fn paint_codepoint(ui: &Ui, codepoint: u32, rect: Rect, color: Color32) {
    if let Some(ch) = char::from_u32(codepoint) {
        paint_glyph(ui, ch, SYMBOL_FAMILY, rect, color);
    }
}

/// 在 rect 里垂直居中画一个字形（`family` 是注册过的字体族名）。
fn paint_glyph(ui: &Ui, ch: char, family: &'static str, rect: Rect, color: Color32) {
    let side = rect.width().min(rect.height());
    if side <= 0.0 {
        return;
    }
    let galley = ui.painter().layout_no_wrap(
        ch.to_string(),
        FontId::new(side, FontFamily::Name(family.into())),
        color,
    );
    ui.painter().galley(
        Pos2::new(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_expected_glyphs() {
        assert!(TGICO_ICONS.len() >= 15);
        assert_eq!(codepoint("premium-lock"), Some(0xea31));
        assert_eq!(codepoint("lock"), Some(0xea2a));
    }

    #[test]
    fn pull_quote_symbols_match_unigram_codepoints() {
        // PullQuote 用实心引号字形
        // 模板匹配 IoU ≈ 0.80。
        assert_eq!(Symbol::QuoteOpen.codepoint(), 0xEB19);
        assert_eq!(Symbol::QuoteClose.codepoint(), 0xEA01);
    }
}
