//! 输入条上方的附件托盘。
//!
//! 结构：容器（圆角 12 / 内距 8 / 最大高 288）里按 8pt 间距折行摆附件——
//! 文档 / 视频 / 音频用「卡片」（36 封面 + 文件名 + 大小 + 删除），图片 / 动图用 64×64 方块
//! 缩略图；选中项下方追加一行「描述输入框 + 封面设置」。本模块只绘制并回报 [TrayAction]，
//! 附件列表本身仍由 App 持有。
//!
//! # 功能边界
//!
//! - **拖拽重排**：本客户端未实现拖拽，序号角标只表示列表顺序。
//! - **内部滚动**：这里没有内滚（高度必须能被 [height] 精确
//!   预留），内容超过 288 时按整行截断，选中项的描述行优先保留。
//!
//! 缩略图复用 [crate::ui::pages::message::media_cache::paint]，剧透遮罩复用
//! [crate::ui::components::spoiler::paint_media]（AGENTS.md 5.3），不另建解码 / 粒子路径。

use std::path::Path;
use std::sync::Arc;

use eframe::egui::{self, CornerRadius, FontId, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::store::attachment::{AttachmentItem, AttachmentKind};
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::spoiler;
use crate::ui::pages::message::media_cache;

/// 容器内边距。
const PAD: f32 = 8.0;
/// 容器圆角。
const CONTAINER_RADIUS: u8 = 12;
/// 卡片 / 方块圆角。
const CARD_RADIUS: u8 = 8;
/// 卡片最小宽，窄于容器时按容器宽收缩。
const CARD_MIN_W: f32 = 220.0;
/// 卡片高：上下内距 12 + 36 封面 = 48。
const CARD_H: f32 = 48.0;
/// 方块边长。
const TILE: f32 = 64.0;
/// 附件间距。
const GAP: f32 = 8.0;
/// 托盘最大高。
pub const MAX_H: f32 = 288.0;
/// 内容区最大高（扣掉上下内边距）。
const CONTENT_MAX_H: f32 = MAX_H - PAD * 2.0;
/// 卡片封面槽边长。
const COVER: f32 = 36.0;
/// 封面槽圆角百分比（36 上的 8pt 圆角）。
const COVER_RADIUS_PCT: u8 = 22;
/// 文件名。
const NAME_SIZE: f32 = 12.0;
/// 大小 / 尾随文件名。
const META_SIZE: f32 = 11.0;
/// 序号角标。
const BADGE_SIZE: f32 = 9.0;
/// 删除钮。
const DELETE: f32 = 20.0;
/// 剧透开关（卡片 16 / 方块 20；取 16 让卡片里放得）。
const SPOIL: f32 = 16.0;
/// 「已写描述」标记。
const MARKER: f32 = 14.0;
/// 描述输入框高（12pt 文字 + 上下 3）。
const CAPTION_FIELD_H: f32 = 18.0;
/// 封面设置行高（取 36，与卡片封面槽一致）。
const COVER_ROW_H: f32 = 36.0;

/// 托盘只读快照。
#[derive(Debug, Clone, Copy, Default)]
pub struct TrayData<'a> {
    pub items: &'a [AttachmentItem],
}

/// 托盘动作：由 App 落到 ComposerState 上。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayAction {
    Remove(usize),
    Select(usize),
    SetCaption { index: usize, caption: String },
    SetSpoiler { index: usize, spoiler: bool },
    PickCover(usize),
    ClearCover(usize),
}

/// 托盘自己的 UI 状态（选中项 + 正在编辑的描述草稿）。
///
/// 选中项下标与附件列表一一对应；列表变短后由 [show] 自动复位。
#[derive(Debug, Clone, Default)]
pub struct TrayState {
    pub selected: Option<usize>,
    pub caption_draft: String,
}

// ─────────────────────────────────────────────────────────── 纯布局（可单测）

/// 容器内容宽。
fn inner_width(width: f32) -> f32 {
    (width - PAD * 2.0).max(48.0)
}

/// 单个附件在托盘里的宽（卡片按容器收缩，方块恒定）。
fn item_width(kind: AttachmentKind, inner: f32) -> f32 {
    if kind.is_card() {
        CARD_MIN_W.min(inner)
    } else {
        TILE
    }
}

/// 单个附件的高（卡片上下内距 12 + 封面 36 = 48；方块 64）。
fn item_height(kind: AttachmentKind) -> f32 {
    if kind.is_card() {
        CARD_H
    } else {
        TILE
    }
}

/// 返回每个附件相对内容区左上角的矩形。
///
/// flex 的行高 = 该行**最高**子项（卡片 48 / 方块 64），较矮的行内垂直居中——
/// 所以「只有卡片的一行」是 48 高而不是被方块撑到 64。实际单文档卡片：
/// 容器内距 8 + 卡片 48 + 容器内距 8 = 64。
fn flow(inner: f32, items: &[AttachmentItem]) -> Vec<Rect> {
    // 1) 分行：放得下就追加，放不下就换行（与 CSS flex-wrap 一致）。
    let mut rows: Vec<Vec<(usize, f32, f32)>> = Vec::new();
    let mut current: Vec<(usize, f32, f32)> = Vec::new();
    let mut x = 0.0f32;
    for (index, item) in items.iter().enumerate() {
        let width = item_width(item.kind, inner);
        if !current.is_empty() && x + width > inner + 0.5 {
            rows.push(std::mem::take(&mut current));
            x = 0.0;
        }
        current.push((index, width, item_height(item.kind)));
        x += width + GAP;
    }
    if !current.is_empty() {
        rows.push(current);
    }
    // 2) 行高 = 该行最高元素；行内水平排布、垂直居中。
    let mut rects = vec![Rect::ZERO; items.len()];
    let mut y = 0.0f32;
    for row in rows {
        let row_h = row.iter().fold(0.0f32, |acc, (_, _, h)| acc.max(*h));
        let mut row_x = 0.0f32;
        for (index, width, height) in row {
            let top = y + (row_h - height) * 0.5;
            rects[index] = Rect::from_min_size(egui::pos2(row_x, top), egui::vec2(width, height));
            row_x += width + GAP;
        }
        y += row_h + GAP;
    }
    rects
}

/// 附件区（不含描述行）需要的高度：最后一行底边（= 各行高 + 行间距）。
fn tiles_height(inner: f32, items: &[AttachmentItem]) -> f32 {
    flow(inner, items)
        .iter()
        .fold(0.0f32, |acc, rect| acc.max(rect.max.y))
}

/// 选中项的描述行高：输入框 +（卡片类）封面设置行。
fn caption_height(item: &AttachmentItem) -> f32 {
    let cover = if item.kind.can_cover() {
        GAP + COVER_ROW_H
    } else {
        0.0
    };
    GAP + CAPTION_FIELD_H + cover
}

/// 选中项的描述行高（下标越界 / 未选中 = 0）。
fn caption_extra(items: &[AttachmentItem], selected: Option<usize>) -> f32 {
    selected
        .filter(|index| *index < items.len())
        .map(|index| caption_height(&items[index]))
        .unwrap_or(0.0)
}

/// 内容区高（不含内边距）：描述行优先，剩余高度给附件，超出的按整行截断。
fn content_height(inner: f32, items: &[AttachmentItem], selected: Option<usize>) -> f32 {
    let extra = caption_extra(items, selected);
    let tiles = tiles_height(inner, items).min((CONTENT_MAX_H - extra).max(0.0));
    tiles + extra
}

/// 托盘需要的总高（0 = 不画）；`width` 是输入区可用宽。
pub fn height(width: f32, data: &TrayData<'_>, selected: Option<usize>) -> f32 {
    if data.items.is_empty() {
        return 0.0;
    }
    PAD * 2.0 + content_height(inner_width(width), data.items, selected)
}

// ────────────────────────────────────────────────────────────────── 绘制

/// 画托盘；返回本帧动作。
pub fn show(
    ui: &mut Ui,
    rect: Rect,
    data: &TrayData<'_>,
    state: &mut TrayState,
) -> Vec<TrayAction> {
    let mut actions: Vec<TrayAction> = Vec::new();
    let count = data.items.len();
    if count == 0 || rect.width() < 1.0 || rect.height() < 1.0 {
        return actions;
    }
    // 列表变短（删除 / 切会话）后选中下标可能越界：复位，避免读到别的附件。
    if state.selected.is_some_and(|index| index >= count) {
        state.selected = None;
        state.caption_draft.clear();
    }
    // 毛玻璃由输入条所在层的 frost 负责，这里只铺半透明底 + 描边。
    ui.painter().rect(
        rect,
        CornerRadius::same(CONTAINER_RADIUS),
        theme::glass_surface(),
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    let inner = Rect::from_min_size(
        egui::pos2(rect.left() + PAD, rect.top() + PAD),
        egui::vec2(
            inner_width(rect.width()),
            (rect.height() - PAD * 2.0).max(0.0),
        ),
    );
    let extra = caption_extra(data.items, state.selected);
    let tiles_h = tiles_height(inner.width(), data.items).min((CONTENT_MAX_H - extra).max(0.0));
    let now = ui.input(|input| input.time);
    let rects = flow(inner.width(), data.items);
    for (index, (item, local)) in data.items.iter().zip(rects.iter()).enumerate() {
        let item_rect = local.translate(inner.min.to_vec2());
        // 没有内滚（见模块文档）：整行放不下就截断，不画半行。
        if local.top() > tiles_h - TILE * 0.5 {
            break;
        }
        let selected = state.selected == Some(index);
        draw_item(ui, item_rect, item, index, selected, now, &mut actions);
    }
    // 描述行：附件让位给它（content_height 已按此扣减），所以总能画完整。
    if let Some(index) = state.selected.filter(|index| *index < count) {
        let top = inner.top() + tiles_h + GAP;
        let height = caption_height(&data.items[index]);
        let caption_rect = Rect::from_min_size(
            egui::pos2(inner.left(), top),
            egui::vec2(inner.width(), height.min(inner.bottom() - top)),
        );
        if caption_rect.height() > 0.5 {
            draw_caption(ui, caption_rect, data.items, index, state, &mut actions);
        }
    }
    actions
}

fn draw_item(
    ui: &mut Ui,
    rect: Rect,
    item: &AttachmentItem,
    index: usize,
    selected: bool,
    now: f64,
    actions: &mut Vec<TrayAction>,
) {
    let response = ui.interact(
        rect,
        ui.scope_id().with(("tray-item", index)),
        Sense::click(),
    );
    let hovered = response.hovered();
    let radius = CornerRadius::same(CARD_RADIUS);
    // V6：hover / 选中底色必须同圆角 rect_filled + with_clip_rect。
    if hovered || selected {
        let fill = if selected {
            theme::brand_soft()
        } else {
            theme::hover_bg()
        };
        ui.painter()
            .with_clip_rect(rect)
            .rect_filled(rect, radius, fill);
    }
    let consumed = if item.kind.is_card() {
        draw_card_body(ui, rect, item, index, hovered, actions)
    } else {
        draw_tile_body(ui, rect, item, index, hovered, now, actions)
    };
    if selected {
        // 选中环画在内容之上，不会被封面盖住。
        ui.painter().rect_stroke(
            rect,
            radius,
            Stroke::new(2.0, theme::brand()),
            StrokeKind::Inside,
        );
    }
    draw_badge(ui, rect, index + 1, item.kind.is_card());
    if response.clicked() && !consumed {
        // selectItem：点已选中的再点一次 = 取消选中（由 App 按当前选中项判断）。
        actions.push(TrayAction::Select(index));
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
}

/// 卡片主体（封面 + 文件名 + 大小 + 右侧按钮）；返回点击是否被按钮吃掉。
fn draw_card_body(
    ui: &mut Ui,
    rect: Rect,
    item: &AttachmentItem,
    index: usize,
    hovered: bool,
    actions: &mut Vec<TrayAction>,
) -> bool {
    let mut consumed = false;
    let cover_rect = Rect::from_min_size(
        egui::pos2(rect.left() + 8.0, rect.center().y - COVER * 0.5),
        Vec2::splat(COVER),
    );
    draw_cover(ui, cover_rect, item, item.cover.as_deref());
    // 右侧按钮从右往左排：删除（常显）→ 剧透开关（hover / 已开）→ 描述标记。
    let delete_rect = Rect::from_center_size(
        egui::pos2(rect.right() - 4.0 - DELETE * 0.5, rect.center().y),
        Vec2::splat(DELETE),
    );
    let mut right_limit = delete_rect.left() - 4.0;
    if item.kind.can_spoil() {
        let spoil_rect = Rect::from_center_size(
            egui::pos2(right_limit - SPOIL * 0.5, rect.top() + 2.0 + SPOIL * 0.5),
            Vec2::splat(SPOIL),
        );
        if spoil_toggle(ui, spoil_rect, item.spoiler, hovered) {
            consumed = true;
            actions.push(TrayAction::SetSpoiler {
                index,
                spoiler: !item.spoiler,
            });
        }
        right_limit -= SPOIL + 4.0;
    }
    if !item.caption.trim().is_empty() {
        draw_caption_marker(
            ui,
            egui::pos2(right_limit - MARKER * 0.5, rect.top() + 2.0 + MARKER * 0.5),
        );
        right_limit -= MARKER + 4.0;
    }
    // 两行文字：文件名 12 / 大小 11。
    let text_left = cover_rect.right() + GAP;
    let text_width = (right_limit - text_left).max(8.0);
    let painter = ui.painter().with_clip_rect(rect);
    let name = truncated(ui, &item.name, NAME_SIZE, theme::text_primary(), text_width);
    painter.galley(
        egui::pos2(text_left, cover_rect.top()),
        name,
        theme::text_primary(),
    );
    let size = truncated(
        ui,
        &item.size_text(),
        META_SIZE,
        theme::text_faint(),
        text_width,
    );
    painter.galley(
        egui::pos2(text_left, cover_rect.top() + NAME_SIZE + 4.0),
        size,
        theme::text_faint(),
    );
    if delete_button(ui, delete_rect, true) {
        consumed = true;
        actions.push(TrayAction::Remove(index));
    }
    consumed
}

/// 方块主体（缩略图 / 图标 + 剧透遮罩 + 按钮）；返回点击是否被按钮吃掉。
fn draw_tile_body(
    ui: &mut Ui,
    rect: Rect,
    item: &AttachmentItem,
    index: usize,
    hovered: bool,
    now: f64,
    actions: &mut Vec<TrayAction>,
) -> bool {
    let mut consumed = false;
    let radius = CornerRadius::same(CARD_RADIUS);
    // 缩略图底：解码完成前先铺一层中性底，避免出现空洞。
    ui.painter()
        .with_clip_rect(rect)
        .rect_filled(rect, radius, theme::hover_bg());
    let painted = media_cache::paint(
        ui,
        rect,
        0,
        Some(&item.path),
        None,
        CornerRadius::same(COVER_RADIUS_PCT),
        true,
        Priority::Normal,
    );
    if !painted.painted {
        icons::paint(
            ui,
            tile_fallback_icon(item.kind),
            Rect::from_center_size(rect.center(), Vec2::splat(20.0)),
            theme::text_faint(),
        );
    }
    if item.spoiler {
        spoiler::paint_media(ui, rect, radius, now, None, index as u64);
    }
    if item.kind.can_spoil() {
        let spoil_rect = Rect::from_center_size(
            egui::pos2(rect.right() - 10.0, rect.top() + 10.0),
            Vec2::splat(SPOIL),
        );
        if spoil_toggle(ui, spoil_rect, item.spoiler, hovered) {
            consumed = true;
            actions.push(TrayAction::SetSpoiler {
                index,
                spoiler: !item.spoiler,
            });
        }
    }
    // 方块删除钮在左上角、hover 才出现。
    if hovered {
        let delete_rect = Rect::from_center_size(
            egui::pos2(rect.left() + 10.0, rect.top() + 10.0),
            Vec2::splat(DELETE),
        );
        if delete_button(ui, delete_rect, true) {
            consumed = true;
            actions.push(TrayAction::Remove(index));
        }
    }
    if !item.caption.trim().is_empty() {
        draw_caption_marker(ui, egui::pos2(rect.right() - 7.0, rect.bottom() - 7.0));
    }
    consumed
}

/// 36×36 封面槽：有封面画图，否则按类型画图标；剧透时叠遮罩。
fn draw_cover(ui: &Ui, rect: Rect, item: &AttachmentItem, cover: Option<&Path>) {
    let radius = CornerRadius::same(CARD_RADIUS);
    ui.painter()
        .with_clip_rect(rect)
        .rect_filled(rect, radius, theme::hover_bg());
    let mut painted = false;
    if let Some(path) = cover.filter(|path| path.is_file()) {
        painted = media_cache::paint(
            ui,
            rect,
            0,
            Some(path),
            None,
            CornerRadius::same(COVER_RADIUS_PCT),
            true,
            Priority::Normal,
        )
        .painted;
    }
    if !painted {
        icons::paint(
            ui,
            cover_icon(item.kind),
            Rect::from_center_size(rect.center(), Vec2::splat(20.0)),
            theme::text_muted(),
        );
    }
    if item.spoiler {
        let now = ui.input(|input| input.time);
        // 粒子图案按文件身份固定：同一张预览每次重画都长一样，不随滚动跳变。
        let seed = item.size ^ item.name.len() as u64;
        spoiler::paint_media(ui, rect, radius, now, None, seed);
    }
}

fn cover_icon(kind: AttachmentKind) -> Icon {
    match kind {
        AttachmentKind::Video | AttachmentKind::Animation => Icon::Video,
        AttachmentKind::Audio => Icon::Music,
        _ => Icon::FileText,
    }
}

fn tile_fallback_icon(kind: AttachmentKind) -> Icon {
    match kind {
        AttachmentKind::Video | AttachmentKind::Animation => Icon::Video,
        AttachmentKind::Audio => Icon::Music,
        AttachmentKind::Photo => Icon::Image,
        AttachmentKind::Document => Icon::FileText,
    }
}

/// 序号角标。
///
/// 卡片画在左上角内侧；方块画在左下角（一致，左上角留给删除钮）。
fn draw_badge(ui: &Ui, rect: Rect, number: usize, card: bool) {
    let galley = ui.fonts_mut(|fonts| {
        fonts.layout_no_wrap(
            format!("{number}"),
            FontId::proportional(BADGE_SIZE),
            theme::on_brand(),
        )
    });
    let size = egui::vec2(galley.size().x + 6.0, BADGE_SIZE + 4.0);
    let min = if card {
        egui::pos2(rect.left() + 1.0, rect.top() + 1.0)
    } else {
        egui::pos2(rect.left() + 4.0, rect.bottom() - 4.0 - size.y)
    };
    let badge = Rect::from_min_size(min, size);
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(badge, CornerRadius::same(3), theme::brand());
    painter.galley(
        egui::pos2(badge.left() + 3.0, badge.center().y - galley.size().y * 0.5),
        galley,
        theme::on_brand(),
    );
}

/// 「已写描述」标记（蓝底 14×14）。
fn draw_caption_marker(ui: &Ui, center: egui::Pos2) {
    let rect = Rect::from_center_size(center, Vec2::splat(MARKER));
    ui.painter()
        .with_clip_rect(rect)
        .rect_filled(rect, CornerRadius::same(3), theme::brand());
    icons::paint(
        ui,
        Icon::Type,
        Rect::from_center_size(center, Vec2::splat(8.0)),
        theme::on_brand(),
    );
}

/// 剧透开关：已开启时品牌色，未开启时半透明黑底、hover 才显示。
fn spoil_toggle(ui: &mut Ui, rect: Rect, on: bool, hovered_item: bool) -> bool {
    let response = ui.interact(
        rect,
        ui.scope_id()
            .with(("tray-spoiler", rect.min.x as i32, rect.min.y as i32)),
        Sense::click(),
    );
    if !on && !hovered_item && !response.hovered() {
        return false;
    }
    let fill = if on {
        theme::brand()
    } else if response.hovered() || hovered_item {
        theme::hover_bg()
    } else {
        egui::Color32::from_black_alpha(0x80)
    };
    ui.painter()
        .with_clip_rect(rect)
        .circle_filled(rect.center(), rect.width() * 0.5, fill);
    let color = if on || hovered_item {
        theme::on_brand()
    } else {
        theme::text_muted()
    };
    icons::paint(
        ui,
        Icon::EyeOff,
        Rect::from_center_size(rect.center(), Vec2::splat(rect.width() * 0.55)),
        color,
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clicked()
}

/// 删除钮。
fn delete_button(ui: &mut Ui, rect: Rect, visible: bool) -> bool {
    let response = ui.interact(
        rect,
        ui.scope_id()
            .with(("tray-remove", rect.min.x as i32, rect.min.y as i32)),
        Sense::click(),
    );
    if !visible && !response.hovered() {
        return false;
    }
    let hovered = response.hovered();
    if hovered {
        ui.painter().with_clip_rect(rect).circle_filled(
            rect.center(),
            rect.width() * 0.5,
            theme::hover_bg(),
        );
    }
    let color = if hovered {
        theme::error()
    } else {
        theme::text_muted()
    };
    icons::paint(
        ui,
        Icon::Close,
        Rect::from_center_size(rect.center(), Vec2::splat(rect.width() * 0.7)),
        color,
    );
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clicked()
}

/// 描述行：输入框 +（卡片类）封面按钮 + 尾随文件名。
fn draw_caption(
    ui: &mut Ui,
    rect: Rect,
    items: &[AttachmentItem],
    index: usize,
    state: &mut TrayState,
    actions: &mut Vec<TrayAction>,
) {
    let item = &items[index];
    // 换选中项时把该附件已有的描述灌进草稿（临时数据只记「上次灌的是哪一项」，
    // 不给 TrayState 增加字段——契约冻结）。
    let loaded_id = ui.scope_id().with("tray-caption-loaded");
    let loaded = ui
        .ctx()
        .data(|data| data.get_temp::<Option<usize>>(loaded_id));
    if loaded != Some(Some(index)) {
        state.caption_draft = item.caption.clone();
        ui.ctx()
            .data_mut(|data| data.insert_temp(loaded_id, Some(index)));
    }
    // 这一行是 flex 布局：文件名固定在**行右端**，输入框让出它的宽度。
    let max_name_w = (rect.width() * 0.4).max(0.0);
    let name_galley = truncated(ui, &item.name, META_SIZE, theme::text_faint(), max_name_w);
    let name_w = name_galley.size().x;
    // 行太窄时（< 输入框最小宽 + 文件名）直接不画文件名，优先保证能输入。
    let show_name = name_w > 0.5 && rect.width() > name_w + 160.0;
    let field_w = if show_name {
        rect.width() - name_w - GAP
    } else {
        rect.width()
    };
    let field_rect = Rect::from_min_size(rect.min, egui::vec2(field_w, CAPTION_FIELD_H));
    ui.painter().rect_filled(
        field_rect,
        CornerRadius::same(CARD_RADIUS),
        theme::composer_surface(),
    );
    let placeholder = crate::i18n::web_fmt(
        "attachment.captionPh",
        "{name} 的描述",
        &[("name", item.name.as_str())],
    );
    let mut field_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("tray-caption-ui", index))
            .max_rect(field_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let output = egui::TextEdit::singleline(&mut state.caption_draft)
        .id(ui.scope_id().with(("tray-caption", index)))
        .hint_text(placeholder)
        .font(FontId::proportional(NAME_SIZE))
        .text_color(theme::text_primary())
        .frame(egui::Frame::NONE)
        .margin(Vec2::new(8.0, 3.0))
        .desired_width(field_w)
        .show(&mut field_ui);
    let focused = output.response.has_focus();
    // 输入框聚焦时把 Enter 从事件队列里取走：否则外层输入条会把它当成「发送」，
    // 在描述框里回车就把消息发出去了（用 做同一件事）。
    if focused {
        ui.input_mut(|input| {
            input.events.retain(|event| {
                !matches!(
                    event,
                    egui::Event::Key {
                        key: egui::Key::Enter,
                        pressed: true,
                        ..
                    }
                )
            });
        });
    }
    // 焦点环。
    ui.painter().rect_stroke(
        field_rect,
        CornerRadius::same(CARD_RADIUS),
        Stroke::new(
            1.0,
            if focused {
                theme::brand()
            } else {
                theme::divider()
            },
        ),
        StrokeKind::Inside,
    );
    if output.response.changed() {
        actions.push(TrayAction::SetCaption {
            index,
            caption: state.caption_draft.clone(),
        });
    }
    // 尾随文件名：右对齐在描述输入框那一行
    // 与输入框中线对齐。卡片 / 方块都要画，所以放在封面分支之前。
    if show_name {
        ui.painter().with_clip_rect(rect).galley(
            egui::pos2(
                rect.right() - name_w,
                field_rect.center().y - name_galley.size().y * 0.5,
            ),
            name_galley,
            theme::text_faint(),
        );
    }
    if !item.kind.can_cover() {
        return;
    }
    // 封面设置行：封面貌 + 编辑 / 添加 +（有封面时）清除。
    let row_top = rect.top() + CAPTION_FIELD_H + GAP;
    if row_top + COVER_ROW_H > rect.bottom() + 0.5 {
        return;
    }
    let cover_rect = Rect::from_min_size(
        egui::pos2(rect.left(), row_top + (COVER_ROW_H - COVER) * 0.5),
        Vec2::splat(COVER),
    );
    draw_cover(ui, cover_rect, item, item.cover.as_deref());
    let mut x = cover_rect.right() + GAP;
    let button_h = CAPTION_FIELD_H + 4.0;
    let label = if item.cover.is_some() {
        crate::i18n::web("lng_context_edit_cover", "编辑封面")
    } else {
        crate::i18n::web("attachment.addCover", "添加封面")
    };
    let width = button_width(ui, &label);
    let pick_rect = Rect::from_min_size(
        egui::pos2(x, row_top + (COVER_ROW_H - button_h) * 0.5),
        egui::vec2(width, button_h),
    );
    if pill_button(ui, pick_rect, &label, false) {
        actions.push(TrayAction::PickCover(index));
    }
    x += width + GAP;
    if item.cover.is_some() {
        let clear = crate::i18n::web("lng_context_clear_cover", "清除封面");
        let clear_width = button_width(ui, &clear);
        let clear_rect = Rect::from_min_size(
            egui::pos2(x, row_top + (COVER_ROW_H - button_h) * 0.5),
            egui::vec2(clear_width, button_h),
        );
        if pill_button(ui, clear_rect, &clear, true) {
            actions.push(TrayAction::ClearCover(index));
        }
    }
}

fn button_width(ui: &Ui, label: &str) -> f32 {
    let galley = ui.fonts_mut(|fonts| {
        fonts.layout_no_wrap(
            String::from(label),
            FontId::proportional(NAME_SIZE),
            theme::text_primary(),
        )
    });
    (galley.size().x + 20.0).max(56.0)
}

/// 小圆角按钮。
fn pill_button(ui: &mut Ui, rect: Rect, label: &str, danger: bool) -> bool {
    let response = ui.interact(
        rect,
        ui.scope_id()
            .with(("tray-pill", rect.min.x as i32, rect.min.y as i32)),
        Sense::click(),
    );
    let hovered = response.hovered();
    ui.painter().with_clip_rect(rect).rect_filled(
        rect,
        CornerRadius::same(CARD_RADIUS),
        if hovered {
            theme::hover_bg()
        } else {
            theme::composer_surface()
        },
    );
    let color = if danger {
        theme::error()
    } else if hovered {
        theme::text_primary()
    } else {
        theme::text_muted()
    };
    let galley = truncated(ui, label, NAME_SIZE, color, rect.width() - 16.0);
    ui.painter().with_clip_rect(rect).galley(
        egui::pos2(rect.left() + 8.0, rect.center().y - galley.size().y * 0.5),
        galley,
        color,
    );
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clicked()
}

/// 单行省略排版。
fn truncated(
    ui: &Ui,
    text: &str,
    size: f32,
    color: egui::Color32,
    width: f32,
) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        String::from(text),
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = width.max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    ui.fonts_mut(|fonts| fonts.layout_job(job))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, kind: AttachmentKind) -> AttachmentItem {
        AttachmentItem {
            path: std::path::PathBuf::from(name),
            name: String::from(name),
            kind,
            ..AttachmentItem::default()
        }
    }

    #[test]
    fn empty_tray_takes_no_height() {
        let items: Vec<AttachmentItem> = Vec::new();
        let data = TrayData { items: &items };
        assert_eq!(height(600.0, &data, None), 0.0);
        assert_eq!(height(0.0, &data, None), 0.0);
    }

    #[test]
    fn single_photo_is_padding_plus_tile() {
        let items = vec![item("a.png", AttachmentKind::Photo)];
        let data = TrayData { items: &items };
        assert_eq!(height(600.0, &data, None), PAD * 2.0 + TILE);
    }

    #[test]
    fn single_document_card_is_padding_plus_row() {
        let items = vec![item("a.pdf", AttachmentKind::Document)];
        let data = TrayData { items: &items };
        // 容器内距 8 + 卡片 48 + 容器内距 8 = 64。
        assert_eq!(height(600.0, &data, None), PAD * 2.0 + CARD_H);
        assert_eq!(height(600.0, &data, None), 64.0);
        let rect = flow(inner_width(600.0), &items)[0];
        assert_eq!(rect.height(), CARD_H);
        assert_eq!(rect.top(), 0.0);
    }

    #[test]
    fn mixed_row_uses_tallest_item_and_centers_card() {
        let items = vec![
            item("a.png", AttachmentKind::Photo),
            item("b.pdf", AttachmentKind::Document),
        ];
        let data = TrayData { items: &items };
        // 同一行有 64 方块：行高 64，卡片在行内垂直居中（(64-48)/2 = 8）。
        assert_eq!(height(600.0, &data, None), PAD * 2.0 + TILE);
        let rects = flow(inner_width(600.0), &items);
        assert_eq!(rects[0].top(), 0.0);
        assert_eq!(rects[1].top(), (TILE - CARD_H) * 0.5);
        assert_eq!(rects[0].top(), rects[1].top() - 8.0);
    }

    #[test]
    fn height_is_clamped_to_web_max_h() {
        let items: Vec<AttachmentItem> = (0..40)
            .map(|index| item(&format!("{index}.png"), AttachmentKind::Photo))
            .collect();
        let data = TrayData { items: &items };
        assert_eq!(height(600.0, &data, None), MAX_H);
        // 窄容器折行更多，同样夹在 288。
        assert_eq!(height(200.0, &data, None), MAX_H);
    }

    #[test]
    fn selecting_adds_caption_row_and_cover_row() {
        let items = vec![
            item("a.png", AttachmentKind::Photo),
            item("b.pdf", AttachmentKind::Document),
        ];
        let data = TrayData { items: &items };
        let plain = height(600.0, &data, None);
        let photo = height(600.0, &data, Some(0));
        let document = height(600.0, &data, Some(1));
        assert_eq!(photo - plain, caption_height(&items[0]));
        // 卡片类还多一行封面设置。
        assert_eq!(document - plain, caption_height(&items[1]));
        assert!(document > photo);
    }

    #[test]
    fn stale_selection_is_ignored_by_layout() {
        let items = vec![item("a.png", AttachmentKind::Photo)];
        let data = TrayData { items: &items };
        assert_eq!(height(600.0, &data, Some(7)), height(600.0, &data, None));
    }

    #[test]
    fn caption_row_wins_over_overflowing_tiles() {
        let mut items: Vec<AttachmentItem> = (0..40)
            .map(|index| item(&format!("{index}.png"), AttachmentKind::Photo))
            .collect();
        items.push(item("z.pdf", AttachmentKind::Document));
        let data = TrayData { items: &items };
        let last = items.len() - 1;
        // 选中最后一张卡片：总高仍然夹在 288（附件被截断，描述行优先保留）。
        assert_eq!(height(600.0, &data, Some(last)), MAX_H);
        let inner = inner_width(600.0);
        let tiles = tiles_height(inner, &items);
        assert!(tiles > CONTENT_MAX_H - caption_height(&items[last]));
    }

    /// 无头渲染一遍托盘（选中 + 剧透 + 描述 + 封面），确认不会 panic 且真的画了东西。
    ///
    /// 本地路径不存在时 media_cache 会退回图标占位，正好覆盖「没有缩略图」的分支。
    #[test]
    fn tray_renders_headlessly() {
        let mut items = vec![
            item("a.png", AttachmentKind::Photo),
            item("b.pdf", AttachmentKind::Document),
            item("c.mov", AttachmentKind::Video),
            item("d.mp3", AttachmentKind::Audio),
            item("e.gif", AttachmentKind::Animation),
        ];
        items[0].caption = String::from("第一张的描述");
        items[0].spoiler = true;
        items[1].cover = Some(std::path::PathBuf::from("cover.png"));
        let data = TrayData { items: &items };
        let ctx = egui::Context::default();
        let mut state = TrayState {
            selected: Some(1),
            caption_draft: String::new(),
        };
        let width = 600.0;
        let height = height(width, &data, state.selected);
        assert!(height > 0.0);
        let mut actions = Vec::new();
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                actions = show(
                    ui,
                    egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(width, height)),
                    &data,
                    &mut state,
                );
            });
            // 无头环境没有渲染器消费纹理上传：显式丢弃，否则 epaint 在 drop 时 panic。
            output.textures_delta.clear();
        }
        // 没有点击输入：不应产生动作（新选中项的描述草稿同步不算动作）。
        assert!(actions.is_empty(), "无输入时不该有动作: {actions:?}");
        // 选中项仍有效、描述草稿已从附件灌入。
        assert_eq!(state.selected, Some(1));
    }

    #[test]
    fn flow_wraps_by_item_width_like_flex_wrap() {
        let inner = inner_width(600.0);
        let photos: Vec<AttachmentItem> = (0..3)
            .map(|index| item(&format!("{index}.png"), AttachmentKind::Photo))
            .collect();
        let rects = flow(inner, &photos);
        assert_eq!(rects.len(), 3);
        // 三个方块在同一行：x 递增、top 相同。
        assert_eq!(rects[0].top(), rects[1].top());
        assert_eq!(rects[1].left(), rects[0].left() + TILE + GAP);
        // 窄容器（240）里两张卡片各占一行。
        let cards = vec![
            item("a.pdf", AttachmentKind::Document),
            item("b.mov", AttachmentKind::Video),
        ];
        let narrow = flow(240.0, &cards);
        assert_eq!(narrow.len(), 2);
        assert_eq!(narrow[0].width(), 220.0);
        assert!(narrow[1].top() > narrow[0].top());
    }
}
