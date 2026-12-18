//! 定位：面板与子菜单的展开方向、翻转与视口夹取。

use eframe::egui::{Pos2, Rect, Vec2};

use super::model::MenuAnchor;
use super::{pos2, PAD};

/// 面板与视口边缘的最小距离。
pub(super) const SCREEN_MARGIN: f32 = 6.0;
/// 控件锚点与面板之间的间隙。
const ELEMENT_GAP: f32 = 6.0;
/// 子菜单与父面板之间的间隙。
const SUBMENU_GAP: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MenuCorner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl MenuCorner {
    pub(super) fn is_left(self) -> bool {
        matches!(self, Self::TopLeft | Self::BottomLeft)
    }

    pub(super) fn is_top(self) -> bool {
        matches!(self, Self::TopLeft | Self::TopRight)
    }

    /// 面板从锚点展开的水平方向：左侧角为 +1（向右），右侧角为 -1（向左）。
    pub(super) fn h_dir(self) -> f32 {
        if self.is_left() {
            1.0
        } else {
            -1.0
        }
    }

    /// 面板从锚点展开的垂直方向：顶部角为 +1（向下），底部角为 -1（向上）。
    pub(super) fn v_dir(self) -> f32 {
        if self.is_top() {
            1.0
        } else {
            -1.0
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Placement {
    /// 最终面板左上角。
    pub(super) pos: Pos2,
    pub(super) corner: MenuCorner,
}

pub(super) fn clamp_pos(pos: Pos2, size: Vec2, viewport: Rect) -> Pos2 {
    let min = viewport.min + Vec2::splat(SCREEN_MARGIN);
    let max = pos2(
        (viewport.right() - SCREEN_MARGIN - size.x).max(min.x),
        (viewport.bottom() - SCREEN_MARGIN - size.y).max(min.y),
    );
    pos2(pos.x.clamp(min.x, max.x), pos.y.clamp(min.y, max.y))
}

pub(super) fn resolve_placement(anchor: MenuAnchor, size: Vec2, viewport: Rect) -> Placement {
    let (pos, corner) = match anchor {
        MenuAnchor::Point(point) => {
            let fits_right = point.x + size.x + SCREEN_MARGIN <= viewport.right();
            let fits_down = point.y + size.y + SCREEN_MARGIN <= viewport.bottom();
            let corner = match (fits_right, fits_down) {
                (true, true) => MenuCorner::TopLeft,
                (false, true) => MenuCorner::TopRight,
                (true, false) => MenuCorner::BottomLeft,
                (false, false) => MenuCorner::BottomRight,
            };
            (
                pos2(
                    if fits_right {
                        point.x
                    } else {
                        point.x - size.x
                    },
                    if fits_down { point.y } else { point.y - size.y },
                ),
                corner,
            )
        }
        MenuAnchor::Element(rect) => {
            let below = rect.bottom() + ELEMENT_GAP;
            let above = rect.top() - ELEMENT_GAP;
            let fits_down = below + size.y + SCREEN_MARGIN <= viewport.bottom();
            let fits_up = above - size.y - SCREEN_MARGIN >= viewport.top();
            let open_down = fits_down || !fits_up;

            let fits_aligned = rect.left() + size.x + SCREEN_MARGIN <= viewport.right();
            let fits_flipped = rect.right() - size.x - SCREEN_MARGIN >= viewport.left();
            let align_left = fits_aligned || !fits_flipped;

            let corner = match (align_left, open_down) {
                (true, true) => MenuCorner::TopLeft,
                (false, true) => MenuCorner::TopRight,
                (true, false) => MenuCorner::BottomLeft,
                (false, false) => MenuCorner::BottomRight,
            };
            (
                pos2(
                    if align_left {
                        rect.left()
                    } else {
                        rect.right() - size.x
                    },
                    if open_down { below } else { above - size.y },
                ),
                corner,
            )
        }
    };

    Placement {
        pos: clamp_pos(pos, size, viewport),
        corner,
    }
}

/// 子菜单优先贴父行右侧；右侧不够时翻到父面板左侧。纵向同样先向下，不够再向上，
/// 最后夹取到视口内。
pub(super) fn resolve_submenu(row: Rect, parent: Rect, size: Vec2, viewport: Rect) -> Placement {
    let fits_right = row.right() + SUBMENU_GAP + size.x + SCREEN_MARGIN <= viewport.right();
    let x = if fits_right {
        row.right() + SUBMENU_GAP
    } else {
        parent.left() - size.x - SUBMENU_GAP
    };

    let below = row.top() - PAD;
    let above = row.bottom() + PAD;
    let fits_down = below + size.y + SCREEN_MARGIN <= viewport.bottom();
    let fits_up = above - size.y - SCREEN_MARGIN >= viewport.top();
    let open_down = fits_down || !fits_up;
    let y = if open_down { below } else { above - size.y };

    let corner = match (fits_right, open_down) {
        (true, true) => MenuCorner::TopLeft,
        (false, true) => MenuCorner::TopRight,
        (true, false) => MenuCorner::BottomLeft,
        (false, false) => MenuCorner::BottomRight,
    };
    Placement {
        pos: clamp_pos(pos2(x, y), size, viewport),
        corner,
    }
}
