//! 常量与几何：面板尺寸常量、宿主类型（Host）与弹层定位计算。
//!
//! 只收 picker 的视觉 / 布局基线与 `Host` 契约，不含状态与绘制。

use std::time::Duration;

use eframe::egui::{Pos2, Rect, Vec2};

pub const COLUMNS: usize = 8;
pub const RADIUS: f32 = 16.0;
/// 分类栏高度：`.sp-cats-row` 的 py-1.5 + 32pt 圆形胶囊 + 1pt 分隔线。
pub const TOOLBAR_HEIGHT: f32 = 45.0;
/// 搜索区总高：`px-3 pt-2 pb-1` + 36pt 输入框。
pub const SEARCH_ROW_HEIGHT: f32 = 48.0;
pub const SEARCH_BOX_HEIGHT: f32 = 36.0;
pub const PANEL_PADDING: f32 = 8.0;
pub const MAX_PANEL_HEIGHT: f32 = 736.0;
pub const SEARCH_DEBOUNCE: Duration = Duration::from_millis(300);
pub const MAX_RECENT: usize = 32;

/// 区块标题行：`.sp-emoji-block-title` 是 11pt 字 + 上下 4/2 内边距。
pub(super) const TITLE_HEIGHT: f32 = 18.0;
pub(super) const TAIL_WIDTH: f32 = 14.0;
pub(super) const TAIL_HEIGHT: f32 = 8.0;
pub(super) const SKIN_CELL: f32 = 36.0;
/// 网格 emoji 视觉字号（EmojiDrawer 用 21px；paint_text 会把位图画到 1.22 倍）。
pub(super) const GRID_GLYPH: f32 = 21.0;
/// 分类栏图标字号：比网格再小一档，避免和格子里的 emoji 抢视觉。
pub(super) const TOOLBAR_GLYPH: f32 = 18.0;
/// 分类栏胶囊边长。
pub(super) const CAT_PILL: f32 = 32.0;
/// 胶囊之间的间距。
pub(super) const CAT_GAP: f32 = 4.0;
/// 分类栏左右内边距。
pub(super) const CAT_EDGE: f32 = 12.0;
/// 展开态内置分类胶囊组的内边距。
pub(super) const CAT_GROUP_PAD: f32 = 2.0;
/// 胶囊组高度：32pt 胶囊 + 上下各 2pt 内边距。
pub(super) const CAT_GROUP_HEIGHT: f32 = CAT_PILL + CAT_GROUP_PAD * 2.0;
/// 合集封面在胶囊里的边长。
pub(super) const CAT_COVER: f32 = 20.0;
/// 推荐合集右下角锁标直径。
pub(super) const CAT_LOCK: f32 = 14.0;
/// 肤色弹层 emoji 字号（36 的格子里约 26pt 可见）。
pub(super) const SKIN_GLYPH: f32 = 21.0;
/// Composer 媒体 pane 顶部 tab 栏高度（图标 + 文案两行，参考分类栏视觉）。
/// 底部 tab 栏：上下 6 内边距 + 40pt 药丸 + 1pt 顶部分隔线。
pub(super) const MEDIA_TABS_HEIGHT: f32 = 53.0;
/// 移动端底部抽屉顶部圆角（贴底的圆角面板）。
pub(super) const MOBILE_RADIUS: u8 = 24;
/// 移动端底部悬浮分段条（表情符号 / GIF / 贴纸 + 关闭钮）的占位高度。
pub(super) const MOBILE_TABS_HEIGHT: f32 = 64.0;

/// 移动端（窄窗 / Android）贴纸 / 表情面板：底部抽屉高度 = 可用高度的约 46%，
/// 夹在 260–460pt 之间；输入法弹起时把抽屉压到键盘上方剩余空间里（至少留出输入条与一行消息）。
pub fn mobile_sheet_height(viewport_height: f32, ime_bottom: f32) -> f32 {
    let available = (viewport_height - ime_bottom).max(0.0);
    let desired = (available * 0.46).clamp(260.0, 460.0);
    desired.min((available - 148.0).max(180.0))
}

/// Four hosts sharing one picker implementation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Host {
    /// Composer: 322 wide, fills the chat body, no tail.
    Composer,
    /// Profile status: 300x320, custom emoji only, with a tail.
    Status,
    /// Message reaction: 300x300, with a tail.
    Reaction { message_id: i64 },
    /// Folder icon: 300x360, Unicode emoji only.
    Folder,
}

impl Host {
    pub const fn allows_static(self) -> bool {
        !matches!(self, Self::Status)
    }

    pub const fn allows_custom(self) -> bool {
        !matches!(self, Self::Folder)
    }

    pub const fn columns(self) -> usize {
        COLUMNS
    }

    pub const fn shows_toolbar(self) -> bool {
        matches!(self, Self::Composer | Self::Folder)
    }

    pub const fn has_tail(self) -> bool {
        matches!(self, Self::Status | Self::Reaction { .. })
    }

    pub const fn width(self) -> f32 {
        match self {
            Self::Composer => 360.0,
            _ => 300.0,
        }
    }

    /// Zero means the composer height is supplied by its available space.
    pub const fn flyout_height(self) -> f32 {
        match self {
            Self::Composer => 420.0,
            Self::Folder => 360.0,
            Self::Status => 320.0,
            Self::Reaction { .. } => 300.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TailSide {
    /// Panel is above its anchor; tail points down.
    Down,
    /// Panel is below its anchor; tail points up.
    Up,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub rect: Rect,
    pub tail: Option<TailSide>,
}

/// Compute overlay placement. composer_bounds is the chat message area.
pub fn placement(
    host: Host,
    anchor: Option<Rect>,
    viewport: Rect,
    composer_bounds: Option<Rect>,
) -> Placement {
    let margin = 8.0;
    let width = host.width().min(viewport.width().max(0.0));

    if matches!(host, Host::Composer) {
        if let Some(body) = composer_bounds {
            let body = body.intersect(viewport);
            let bottom = body.bottom() - margin;
            let height = host
                .flyout_height()
                .min((body.height() - margin * 2.0).max(200.0));
            let rect = Rect::from_min_size(
                Pos2::new(body.right() - width - 12.0, bottom - height),
                Vec2::new(width, height),
            );
            return Placement {
                rect: clamp_rect(rect, viewport, margin),
                tail: None,
            };
        }

        let anchor = anchor.unwrap_or(Rect::from_min_size(
            Pos2::new(viewport.right() - 60.0, viewport.bottom() - 100.0),
            Vec2::splat(24.0),
        ));
        let height = (viewport.height() - 140.0).clamp(240.0, MAX_PANEL_HEIGHT);
        let rect = Rect::from_min_size(
            Pos2::new(anchor.right() - width, anchor.top() - 10.0 - height),
            Vec2::new(width, height),
        );
        return Placement {
            rect: clamp_rect(rect, viewport, margin),
            tail: None,
        };
    }

    let height = host.flyout_height().min(viewport.height().max(0.0));
    let anchor = anchor.unwrap_or(Rect::from_min_size(
        Pos2::new(viewport.right() - width - 80.0, 120.0),
        Vec2::splat(24.0),
    ));
    let left = anchor.center().x - width / 2.0;
    let gap = if host.has_tail() {
        TAIL_HEIGHT + 6.0
    } else {
        margin
    };
    let above = anchor.top() - height - gap;
    let below = anchor.bottom() + gap;
    let fits_above = above >= margin;
    let fits_below = below + height <= viewport.bottom() - margin;
    let prefer_above = matches!(host, Host::Reaction { .. }) || !fits_below;
    let (top, tail) = if prefer_above && fits_above {
        (above, host.has_tail().then_some(TailSide::Down))
    } else if fits_below {
        (below, host.has_tail().then_some(TailSide::Up))
    } else {
        (above, host.has_tail().then_some(TailSide::Down))
    };
    let rect = Rect::from_min_size(Pos2::new(left, top), Vec2::new(width, height));
    Placement {
        rect: clamp_rect(rect, viewport, margin),
        tail,
    }
}

fn clamp_rect(rect: Rect, viewport: Rect, margin: f32) -> Rect {
    let max_x = (viewport.width() - rect.width() - margin * 2.0).max(0.0);
    let max_y = (viewport.height() - rect.height() - margin * 2.0).max(0.0);
    Rect::from_min_size(
        Pos2::new(
            viewport.left() + margin + (rect.left() - viewport.left() - margin).clamp(0.0, max_x),
            viewport.top() + margin + (rect.top() - viewport.top() - margin).clamp(0.0, max_y),
        ),
        rect.size(),
    )
}

/// A custom emoji. label and fallback are used by the built-in placeholder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomEmoji {
    pub id: i64,
    pub label: String,
    pub fallback: String,
}

impl CustomEmoji {
    pub fn new(id: i64, label: impl Into<String>) -> Self {
        let label = label.into();
        let fallback = label.chars().next().unwrap_or('★').to_string();
        Self {
            id,
            label,
            fallback,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomEmojiGroup {
    pub title: String,
    pub emoji: Vec<CustomEmoji>,
}
