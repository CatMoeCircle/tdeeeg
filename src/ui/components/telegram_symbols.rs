//! Telegram 符号字体（assets/fonts/telegram.ttf，家族 `telegram-symbols`）的字形绘制入口。
//!
//! 只注册为独立字体族 `telegram-symbols`，按码点画按钮类型图标、引用引号、摘要 / 清单 /
//! Story 等图标和文件夹图标，不参与正文回退，避免私用区字符被误用。

use eframe::egui::{Color32, FontFamily, FontId, Pos2, Rect, Ui};

/// egui 字体族名（theme::install_system_font 注册）。
pub const SYMBOL_FAMILY: &str = "telegram-symbols";

/// Telegram 符号字体里的字形。
///
/// 这些是 `telegram.ttf` 的**实心**字形（`Icons.CopyFilled16` 等），
/// 与旧 `tgico.ttf` 的描边图标码点不通用。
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
    /// 买按钮的卡片图标（也用于资料页钱包胶囊）。
    Card,
    /// 清单服务消息：已完成项。
    TodoDone,
    /// 清单服务消息：新增任务。
    TodoAdd,
    /// 清单服务消息：未完成项。
    TodoUndone,
    /// AI 摘要头按钮（错误 / 未激活 / 无摘要）。
    SummaryCollapse,
    /// 消息下方的评论入口条。
    Comments,
    /// 已注销 / 空账户的幽灵头像。
    DeletedAccount,
    /// AI 摘要头按钮（摘要激活）。
    SummaryExpand,
    /// 壁纸预览「应用给双方」的非 Premium 锁标。
    Lock,
    /// 设置隐私页 Premium 项的锁标。
    PremiumLock,
    /// Story 未点赞的空心爱心。
    Favorite,
    /// Story 已点赞 / 观看者 reaction 的实心爱心。
    FavoriteFilled,
}

impl Symbol {
    /// 字形码点（telegram.ttf 的私用区）。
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
            Self::Card => 0xF790,
            Self::TodoDone => 0xEAD3,
            Self::TodoAdd => 0xEAD2,
            Self::TodoUndone => 0xEAD4,
            Self::SummaryCollapse => 0xEAF7,
            Self::Comments => 0xE91D,
            Self::DeletedAccount => 0xE91A,
            Self::SummaryExpand => 0xEAFA,
            Self::Lock => 0xEA87,
            Self::PremiumLock => 0xE9BE,
            Self::Favorite => 0xE942,
            Self::FavoriteFilled => 0xE941,
        }
    }
}

/// 在 rect 里画一个 `telegram.ttf` 符号字形。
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
