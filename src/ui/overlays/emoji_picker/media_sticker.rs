//! 贴纸 pane：搜索框 + 贴纸集胶囊行 + 分组网格（收藏 / 最近 / 已安装集合）+ 贴纸右键菜单。
//!
//! 样式 / （Tailwind 的 px 直接当 pt）
//! 交互与文案 key。
//! 数据与动作走 media_contract，格子绘制复用 media::draw_media_tile。

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align2, FontId, Id, LayerId, Order, Pos2, Rect, Sense, Stroke, TextEdit, Ui, UiBuilder,
    Vec2,
};

use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::sticker as sticker_paint;

use super::media::{draw_media_empty, draw_media_tile, truncate_chars, MediaTileKind};
use super::media_contract::{
    MediaAction, MediaCache, MediaPane, MediaPaneState, MediaTileRenderer, StickerContract,
    StickerGroupContract, StickerGroupKind,
};
use super::metrics::{PANEL_PADDING, SEARCH_DEBOUNCE};
use super::model::{PickerOptions, PickerState, ScrollAnim, SCROLL_SETTLE_DELAY};

/// 搜索区总高（px-3 pt-2 pb-1 + 36pt 输入框：8 + 36 + 4）。
const SEARCH_AREA_HEIGHT: f32 = 48.0;
/// 搜索框本体高（text-sm 的 24pt 行高 + py-1.5 上下各 6）。
const SEARCH_BOX_HEIGHT: f32 = 36.0;
/// 搜索框左右外边距与内部左右内边距（都是 px-3）。
const SEARCH_SIDE_MARGIN: f32 = 12.0;
const SEARCH_INNER_PADDING: f32 = 12.0;
/// 搜索框内子项间距（gap-2）。
const SEARCH_GAP: f32 = 8.0;
/// 放大镜 / 清除按钮边长（w-4 h-4）。
const SEARCH_ICON: f32 = 16.0;
/// 搜索框圆角（rounded-lg）与输入字号（text-sm）。
const SEARCH_RADIUS: u8 = 8;
const SEARCH_FONT: f32 = 14.0;
/// 搜索框上下留白：外层 pt-2 / pb-1。
const SEARCH_PADDING_TOP: f32 = 8.0;

/// 胶囊行左右外边距（px-3）、上下内边距（py-1）与子项间距（gap-1）。
const CHIPS_SIDE_MARGIN: f32 = 12.0;
const CHIPS_PADDING_Y: f32 = 4.0;
const CHIPS_GAP: f32 = 4.0;
/// 胶囊高（py-1 + text-xs 16 = 24）、圆角（rounded-lg）、左右内边距（px-2.5）。
const CHIP_HEIGHT: f32 = 24.0;
const CHIP_RADIUS: u8 = 8;
const CHIP_PADDING_X: f32 = 10.0;
/// 胶囊最大宽（max-w-36）与字号（text-xs）。
const CHIP_MAX_WIDTH: f32 = 144.0;
const CHIP_FONT: f32 = 12.0;
/// 胶囊行总高：上下留白 + 胶囊 + 1pt 底部细分隔线。
const CHIPS_HEIGHT: f32 = CHIP_HEIGHT + CHIPS_PADDING_Y * 2.0 + 1.0;

/// 分组标题行高（pt-1.5 pb-1 + 11pt 文本约 16.5 取整 26）、标题字号与左右内边距（px-1）。
const GROUP_HEADER_HEIGHT: f32 = 26.0;
const GROUP_TITLE_FONT: f32 = 11.0;
const GROUP_HEADER_PADDING: f32 = 4.0;
/// 分组末尾留白（mb-2）与分组之间的 1pt 分隔线。
const GROUP_TAIL: f32 = 8.0;
const GROUP_DIVIDER: f32 = 1.0;

/// 贴纸网格：固定 5 列（一排 5 个）、格间距 4（gap-1）。
const GRID_COLUMNS: usize = 5;
const GRID_GAP: f32 = 4.0;
/// 格子高宽比：比正方形略高，一排 5 个时不再显得扁。
const GRID_TILE_ASPECT: f32 = 1.14;
/// 懒加载分组最多补 8 个骨架格（slice(0, 8)）。
const LAZY_SKELETON_MAX: usize = 8;

/// 右键菜单：行高 32、面板宽 186、内边距 5、行圆角 6（与全站菜单同一套观感）。
const MENU_ROW_HEIGHT: f32 = 32.0;
const MENU_WIDTH: f32 = 186.0;
const MENU_PADDING: f32 = 5.0;
const MENU_ROW_RADIUS: u8 = 6;
const MENU_FONT: f32 = 13.0;
/// 菜单行内左图标边长与文字起始缩进。
const MENU_ICON: f32 = 16.0;
const MENU_TEXT_INDENT: f32 = 32.0;

/// 右键菜单要操作的目标：菜单本身存在 egui 内存里，跨帧保持。
#[derive(Clone, Copy)]
struct StickerMenuState {
    /// 弹出位置（右键时的指针位置）。
    position: Pos2,
    file_id: i32,
    is_favorite: bool,
    /// 该贴纸来自「最近使用」分组：只有这类格子才提供「从最近中删除」。
    is_recent: bool,
}

/// 右键菜单里被点中的条目。
#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuChoice {
    ToggleFavorite,
    RemoveRecent,
}

/// 画分组网格时共享的几何与宿主资源。
struct GroupContext<'a> {
    width: f32,
    tile: Vec2,
    /// 内容原点（屏幕坐标）：把 allocate 出来的矩形换算成 viewport 用的内容坐标。
    origin: Pos2,
    viewport: Rect,
    renderer: Option<&'a dyn MediaTileRenderer>,
    /// 当前用户是否 Premium：非会员点会员贴纸只提示订阅，不发 SelectSticker。
    premium_user: bool,
    /// 是否登记可见格子：滚动途中不登记，宿主就不会给「只是路过」的格子排下载。
    collect: bool,
}

/// 本帧画进可视区的范围：宿主据此只给这些格子排下载 / 补拉贴纸集。
#[derive(Default)]
struct VisibleMedia {
    groups: Vec<String>,
    thumbs: Vec<i32>,
    mains: Vec<i32>,
}

impl VisibleMedia {
    fn tile(&mut self, sticker: &StickerContract) {
        if sticker.thumbnail_file_id > 0 {
            self.thumbs.push(sticker.thumbnail_file_id);
        }
        self.mains.push(sticker.file_id);
    }
}

/// 贴纸格尺寸：5 列、gap 4，360 宽时宽 = (360 - 16 - 16) / 5 ≈ 65.6pt，高约 75pt。
pub(super) fn grid_tile(width: f32) -> Vec2 {
    let inner = (width - PANEL_PADDING * 2.0).max(0.0);
    let tile = ((inner - GRID_GAP * (GRID_COLUMNS - 1) as f32) / GRID_COLUMNS as f32).max(24.0);
    Vec2::new(tile, (tile * GRID_TILE_ASPECT).round())
}

pub(super) fn rows_for(count: usize) -> usize {
    count.div_ceil(GRID_COLUMNS)
}

/// 网格内容高：行数 x 格高 + 行间距。
pub(super) fn grid_height(tile: Vec2, count: usize) -> f32 {
    let rows = rows_for(count);
    if rows == 0 {
        0.0
    } else {
        rows as f32 * tile.y + (rows - 1) as f32 * GRID_GAP
    }
}

/// 分组要占用的格子数：懒加载组按 set 的总数预留（滚动条不跳），其余按已加载数量。
fn group_cell_count(group: &StickerGroupContract) -> usize {
    if group.lazy {
        group.size.max(group.stickers.len())
    } else {
        group.stickers.len()
    }
}

fn group_height(tile: Vec2, group: &StickerGroupContract) -> f32 {
    GROUP_DIVIDER + GROUP_HEADER_HEIGHT + grid_height(tile, group_cell_count(group)) + GROUP_TAIL
}

fn total_height(media: &MediaPaneState, tile: Vec2) -> f32 {
    media
        .sticker_groups
        .iter()
        .map(|group| group_height(tile, group))
        .sum()
}

/// 分组头在内容坐标系里的 y：胶囊跳转与滚动定位共用。
fn group_offset(media: &MediaPaneState, tile: Vec2, key: &str) -> f32 {
    let mut offset = 0.0;
    for group in &media.sticker_groups {
        if group.key == key {
            // 落到分组上方再回退 4pt，别把分隔线顶出视口。
            return (offset + GROUP_DIVIDER - 4.0).max(0.0);
        }
        offset += group_height(tile, group);
    }
    0.0
}

fn sticker_menu_id(host: super::metrics::Host) -> Id {
    Id::unique(("emoji-media-sticker-menu", host))
}

/// 顶部搜索框：外层 pt-2/pb-1、内层 36pt 圆角框 + 放大镜 + text-sm 输入 + 有内容时的清除钮。
fn draw_search_box(ui: &mut Ui, state: &mut PickerState) {
    let width = state.effective_width();
    let (area, _) = ui.allocate_exact_size(Vec2::new(width, SEARCH_AREA_HEIGHT), Sense::hover());
    let box_rect = Rect::from_min_size(
        Pos2::new(
            area.left() + SEARCH_SIDE_MARGIN,
            area.top() + SEARCH_PADDING_TOP,
        ),
        Vec2::new(
            (width - SEARCH_SIDE_MARGIN * 2.0).max(0.0),
            SEARCH_BOX_HEIGHT,
        ),
    );
    // bg-black/5（深色 white/10）：复用次按钮底，等价于同一档中性半透明填充。
    ui.painter().rect_filled(
        box_rect,
        egui::CornerRadius::same(SEARCH_RADIUS),
        theme::secondary_button_bg(),
    );

    let icon_rect = Rect::from_center_size(
        Pos2::new(
            box_rect.left() + SEARCH_INNER_PADDING + SEARCH_ICON / 2.0,
            box_rect.center().y,
        ),
        Vec2::splat(SEARCH_ICON),
    );
    icons::paint(ui, Icon::Search, icon_rect, theme::text_muted());

    let has_query = !state.media_query.is_empty();
    let clear_width = if has_query {
        SEARCH_ICON + SEARCH_GAP
    } else {
        0.0
    };
    let edit_rect = Rect::from_min_max(
        Pos2::new(icon_rect.right() + SEARCH_GAP, box_rect.top() + 6.0),
        Pos2::new(
            box_rect.right() - SEARCH_INNER_PADDING - clear_width,
            box_rect.bottom() - 6.0,
        ),
    );
    let mut edit_ui = ui.new_child(UiBuilder::new().max_rect(edit_rect));
    edit_ui.set_clip_rect(edit_ui.clip_rect().intersect(edit_rect));
    let response = edit_ui.add(
        TextEdit::singleline(&mut state.media_query)
            .id_salt(("emoji-media-search", state.host))
            .font(FontId::proportional(SEARCH_FONT))
            .text_color(theme::text_primary())
            .frame(egui::Frame::new())
            .margin(egui::Margin::ZERO)
            .align(egui::Align2::LEFT_CENTER)
            .desired_width(edit_rect.width())
            .hint_text(crate::i18n::tr("Search", "Search")),
    );

    let mut changed = response.changed();
    if has_query {
        let clear_rect = Rect::from_min_size(
            Pos2::new(
                box_rect.right() - SEARCH_INNER_PADDING - SEARCH_ICON,
                box_rect.top() + 10.0,
            ),
            Vec2::splat(SEARCH_ICON),
        );
        let clear = ui.interact(
            clear_rect,
            ui.scope_id().with(("emoji-media-search-clear", state.host)),
            Sense::click(),
        );
        icons::paint(
            ui,
            Icon::Close,
            clear_rect,
            if clear.hovered() {
                theme::text_primary()
            } else {
                theme::text_muted()
            },
        );
        if clear.clicked() {
            state.media_query.clear();
            state.media_query_changed_at = Some(Instant::now());
            changed = true;
        }
    }
    if changed {
        state.media_query_changed_at = Some(Instant::now());
    }
    // 停手 SEARCH_DEBOUNCE 之后才把查询交给宿主（清空同样走这一条，只是立刻到期）。
    if let Some(changed_at) = state.media_query_changed_at {
        if changed_at.elapsed() >= SEARCH_DEBOUNCE {
            state.media_query_changed_at = None;
            state.media_actions.push(MediaAction::SearchMedia {
                pane: MediaPane::Sticker,
                query: state.media_query.trim().to_string(),
            });
        }
    }
}

/// 贴纸集胶囊行（仅浏览态）：横向滚动、选中品牌底 + 品牌字色，返回被点中的分组 key。
fn draw_group_chips(
    ui: &mut Ui,
    state: &mut PickerState,
    media: &MediaPaneState,
) -> Option<String> {
    let width = state.effective_width();
    let (row, _) = ui.allocate_exact_size(Vec2::new(width, CHIPS_HEIGHT), Sense::hover());
    ui.painter().line_segment(
        [
            Pos2::new(row.left(), row.bottom()),
            Pos2::new(row.right(), row.bottom()),
        ],
        Stroke::new(1.0, theme::divider()),
    );
    let inner = Rect::from_min_max(
        Pos2::new(row.left() + CHIPS_SIDE_MARGIN, row.top() + CHIPS_PADDING_Y),
        Pos2::new(
            row.right() - CHIPS_SIDE_MARGIN,
            row.bottom() - CHIPS_PADDING_Y - 1.0,
        ),
    );
    let mut row_ui = ui.new_child(UiBuilder::new().max_rect(inner));
    row_ui.set_clip_rect(row_ui.clip_rect().intersect(inner));
    // 胶囊行只有横向滚动：把滚轮的纵向 delta 也映射到横向，鼠标滚轮即可左右翻。
    row_ui.style_mut().always_scroll_the_only_direction = true;
    let mut clicked = None;
    egui::ScrollArea::horizontal()
        .id_salt(("emoji-media-chips", state.host))
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .auto_shrink([false, true])
        .show(&mut row_ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(CHIPS_GAP, 0.0);
                for group in &media.sticker_groups {
                    let selected = media.active_group.as_deref() == Some(group.key.as_str());
                    let color = if selected {
                        theme::brand()
                    } else {
                        theme::text_muted()
                    };
                    let galley = ui.painter().layout_no_wrap(
                        truncate_chars(&group.title, 14),
                        FontId::proportional(CHIP_FONT),
                        color,
                    );
                    let chip_width = (galley.size().x + CHIP_PADDING_X * 2.0).min(CHIP_MAX_WIDTH);
                    let (chip, response) =
                        ui.allocate_exact_size(Vec2::new(chip_width, CHIP_HEIGHT), Sense::click());
                    if selected {
                        ui.painter().rect_filled(
                            chip,
                            egui::CornerRadius::same(CHIP_RADIUS),
                            theme::brand_soft(),
                        );
                    } else if response.hovered() {
                        ui.painter().rect_filled(
                            chip,
                            egui::CornerRadius::same(CHIP_RADIUS),
                            theme::hover_bg(),
                        );
                    }
                    ui.painter().galley(
                        Pos2::new(
                            chip.center().x - galley.size().x / 2.0,
                            chip.center().y - galley.size().y / 2.0,
                        ),
                        galley,
                        color,
                    );
                    if response.clicked() {
                        clicked = Some(group.key.clone());
                    }
                }
            });
        });
    clicked
}

/// 单个分组：1pt 分隔线 + 26pt 标题行 + 4 列虚拟化网格 + 8pt 组尾。
fn draw_group(
    ui: &mut Ui,
    state: &mut PickerState,
    group: &StickerGroupContract,
    ctx: &GroupContext<'_>,
    menu: &mut Option<StickerMenuState>,
    visible: &mut VisibleMedia,
) -> f32 {
    let (divider, _) = ui.allocate_exact_size(Vec2::new(ctx.width, GROUP_DIVIDER), Sense::hover());
    // 与格子一样要换算到内容坐标再判可见：allocate 出来的是屏幕坐标。
    let divider_top = divider.top() - ctx.origin.y;
    if divider_top + GROUP_DIVIDER > ctx.viewport.top() && divider_top < ctx.viewport.bottom() {
        ui.painter().line_segment(
            [
                Pos2::new(divider.left(), divider.bottom()),
                Pos2::new(divider.right(), divider.bottom()),
            ],
            Stroke::new(GROUP_DIVIDER, theme::divider()),
        );
    }

    let (header, _) =
        ui.allocate_exact_size(Vec2::new(ctx.width, GROUP_HEADER_HEIGHT), Sense::hover());
    let header_top = header.top() - ctx.origin.y;
    if header_top + GROUP_HEADER_HEIGHT > ctx.viewport.top() && header_top < ctx.viewport.bottom() {
        ui.painter().text(
            Pos2::new(
                header.left() + PANEL_PADDING + GROUP_HEADER_PADDING,
                header.center().y,
            ),
            Align2::LEFT_CENTER,
            truncate_chars(&group.title, 24),
            FontId::proportional(GROUP_TITLE_FONT),
            theme::text_faint(),
        );
        // 懒加载组右侧补总数（Stickers 计数；已加载的组不重复显示）。
        if group.lazy && group.size > 0 {
            let size = group.size.min(i64::MAX as usize) as i64;
            let count = crate::i18n::tr_plural("Stickers", "{0} 张表情", size);
            ui.painter().text(
                Pos2::new(
                    header.right() - PANEL_PADDING - GROUP_HEADER_PADDING,
                    header.center().y,
                ),
                Align2::RIGHT_CENTER,
                count,
                FontId::proportional(GROUP_TITLE_FONT - 1.0),
                theme::text_faint(),
            );
        }
    }

    let cells = group_cell_count(group);
    let loaded = group.stickers.len();
    let rows = rows_for(cells);
    let total = grid_height(ctx.tile, cells);
    // 分组头进了可视区：把 key 记下来，宿主据此补拉还没加载的贴纸集
    // （ChoosingGroupHeaderContainer 里做的就是这件事）。
    let mut group_visible = row_is_visible(&header, ctx) || row_is_visible(&divider, ctx);
    let row_pitch = ctx.tile.y + GRID_GAP;
    let grid_top = header.bottom() - ctx.origin.y;
    let first_row = if rows == 0 || grid_top >= ctx.viewport.top() {
        0
    } else {
        (((ctx.viewport.top() - grid_top) / row_pitch).floor() as usize).min(rows)
    };
    let last_row = if rows == 0 || grid_top + total <= ctx.viewport.bottom() {
        rows
    } else {
        ((((ctx.viewport.bottom() - grid_top) / row_pitch).ceil() as usize) + 1).min(rows)
    };
    let last_row = last_row.max(first_row);
    if first_row < last_row {
        group_visible = true;
    }
    if group_visible && ctx.collect {
        visible.groups.push(group.key.clone());
    }
    // 行级虚拟化：可视区间外的行只用一次 allocate 占位，不再逐行 allocate / 命中。
    // 已安装集合动辄几十组、上千行，逐行布局正是滚动卡顿的主要来源。
    if first_row >= rows {
        ui.allocate_space(Vec2::new(ctx.width, total));
    } else {
        if first_row > 0 {
            ui.allocate_space(Vec2::new(ctx.width, first_row as f32 * row_pitch));
        }
        let mut drawn = first_row;
        let mut drawn_height = 0.0;
        for row in first_row..last_row {
            let row_height = if row + 1 == rows {
                ctx.tile.y
            } else {
                row_pitch
            };
            let (row_rect, _) =
                ui.allocate_exact_size(Vec2::new(ctx.width, row_height), Sense::hover());
            drawn = row + 1;
            drawn_height += row_height;

            for column in 0..GRID_COLUMNS {
                let index = row * GRID_COLUMNS + column;
                if index >= cells {
                    break;
                }
                let tile_rect = Rect::from_min_size(
                    Pos2::new(
                        row_rect.left() + PANEL_PADDING + column as f32 * (ctx.tile.x + GRID_GAP),
                        row_rect.top(),
                    ),
                    ctx.tile,
                );
                if index < loaded {
                    let sticker = &group.stickers[index];
                    if ctx.collect {
                        visible.tile(sticker);
                    }
                    // 格子 id 必须带分组 key：分组重建 / 懒加载替换后 index 会指向别的贴纸。
                    let id =
                        Id::unique(("emoji-media-sticker", state.host, group.key.as_str(), index));
                    // 滚动途中 frozen：已加载的贴纸继续清晰，未加载的保持骨架。
                    if draw_media_tile(
                        ui,
                        ctx.renderer,
                        tile_rect,
                        id,
                        MediaTileKind::Sticker(sticker),
                        !ctx.collect,
                    ) {
                        // 会员贴纸：非会员发不出去（TDLib 会拒绝），改为提示订阅；
                        // 右键菜单不经过这里，收藏 / 取消收藏仍然可用。
                        if sticker.premium && !ctx.premium_user {
                            state.media_actions.push(MediaAction::PremiumRequired);
                        } else {
                            state.media_actions.push(MediaAction::SelectSticker {
                                set_id: sticker.set_id,
                                file_id: sticker.file_id,
                            });
                        }
                    }
                    if menu.is_none() {
                        if let Some(position) = secondary_click_position(ui, tile_rect) {
                            *menu = Some(StickerMenuState {
                                position,
                                file_id: sticker.file_id,
                                is_favorite: sticker.is_favorite,
                                is_recent: group.kind == StickerGroupKind::Recent,
                            });
                        }
                    }
                } else if group.lazy && index < loaded + LAZY_SKELETON_MAX {
                    // 懒加载：前 8 个未加载格画骨架，其余留空（高度已按 size 预留）。
                    sticker_paint::paint_placeholder(ui, tile_rect.shrink(2.0), None);
                }
            }
        }
        let consumed = if drawn == first_row {
            first_row as f32 * row_pitch
        } else {
            first_row as f32 * row_pitch + drawn_height
        };
        let rest = total - consumed;
        if rest > 0.0 {
            ui.allocate_space(Vec2::new(ctx.width, rest));
        }
    }
    ui.allocate_space(Vec2::new(ctx.width, GROUP_TAIL));
    group_height(ctx.tile, group)
}

/// allocate 出来的屏幕矩形与 show_viewport 的内容坐标视口做交叉判定。
fn row_is_visible(rect: &Rect, ctx: &GroupContext<'_>) -> bool {
    let top = rect.top() - ctx.origin.y;
    top + rect.height() > ctx.viewport.top() && top < ctx.viewport.bottom()
}

/// 右键命中：指针在格子内且右键刚按下（不复用 draw_media_tile 的 Response，避免重复注册 id）。
fn secondary_click_position(ui: &Ui, rect: Rect) -> Option<Pos2> {
    let (clicked, position) = ui.input(|input| {
        (
            input.pointer.button_clicked(egui::PointerButton::Secondary),
            // 用交互坐标：触控/无悬停事件（latest_pos 为空）时也要能落在右键的格子上。
            input.pointer.interact_pos(),
        )
    });
    let position = position?;
    (clicked && rect.contains(position) && ui.clip_rect().contains(position)).then_some(position)
}

/// 贴纸右键菜单：收藏 / 取消收藏，最近分组额外提供「从最近中删除」。
fn draw_sticker_menu(ui: &mut Ui, state: &mut PickerState) {
    let menu_id = sticker_menu_id(state.host);
    let Some(menu) = ui
        .ctx()
        .data(|data| data.get_temp::<StickerMenuState>(menu_id))
    else {
        return;
    };
    let popup_id = menu_id.with("popup");
    let favorite_label = if menu.is_favorite {
        crate::i18n::tr("DeleteFromFavorites", "DeleteFromFavorites")
    } else {
        crate::i18n::tr("AddToFavorites", "AddToFavorites")
    };
    let recent_label = crate::i18n::tr("DeleteFromRecent", "从最近使用列表中删除");
    let frame = egui::Frame::new()
        .fill(theme::popover_bg())
        .stroke(Stroke::new(1.0, theme::popover_border()))
        .corner_radius(egui::CornerRadius::same(SEARCH_RADIUS))
        .shadow(theme::popover_shadow())
        .inner_margin(egui::Margin::same(MENU_PADDING as i8));
    let mut open = true;
    let mut choice = None;
    super::paint::show_popup_catcher(ui.ctx(), popup_id.with("outside_catcher"));
    egui::Popup::new(
        popup_id,
        ui.ctx().clone(),
        menu.position,
        LayerId::new(Order::Foreground, popup_id),
    )
    .open_bool(&mut open)
    .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
    .width(MENU_WIDTH)
    .frame(frame)
    .show(|ui| {
        ui.set_width(MENU_WIDTH - MENU_PADDING * 2.0);
        if menu_row(ui, Icon::Star, &favorite_label, false) {
            choice = Some(MenuChoice::ToggleFavorite);
        }
        if menu.is_recent {
            ui.add_space(2.0);
            if menu_row(ui, Icon::Trash2, &recent_label, true) {
                choice = Some(MenuChoice::RemoveRecent);
            }
        }
    });
    let file_id = menu.file_id;
    match choice {
        Some(MenuChoice::ToggleFavorite) => {
            state
                .media_actions
                .push(MediaAction::ToggleFavoriteSticker { file_id });
            close_sticker_menu(ui.ctx(), menu_id, popup_id);
        }
        Some(MenuChoice::RemoveRecent) => {
            state
                .media_actions
                .push(MediaAction::RemoveRecentSticker { file_id });
            close_sticker_menu(ui.ctx(), menu_id, popup_id);
        }
        // 菜单被 Esc / 点外部 / 点空白关掉时，同步清掉内存里的菜单状态。
        None => {
            if !open {
                close_sticker_menu(ui.ctx(), menu_id, popup_id);
            }
        }
    }
}

fn close_sticker_menu(ctx: &egui::Context, menu_id: Id, popup_id: Id) {
    ctx.data_mut(|data| data.remove::<StickerMenuState>(menu_id));
    egui::Popup::close_id(ctx, popup_id);
}

/// 菜单行：紧凑单行（图标 + 文案），危险项用主题错误色。
fn menu_row(ui: &mut Ui, icon: Icon, label: &str, danger: bool) -> bool {
    let width = ui.available_width();
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, MENU_ROW_HEIGHT), Sense::click());
    let color = if danger {
        theme::error()
    } else {
        theme::text_primary()
    };
    if response.hovered() {
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(MENU_ROW_RADIUS),
            theme::hover_bg(),
        );
    }
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(
            Pos2::new(rect.left() + MENU_TEXT_INDENT / 2.0, rect.center().y),
            Vec2::splat(MENU_ICON),
        ),
        color,
    );
    ui.painter().text(
        Pos2::new(rect.left() + MENU_TEXT_INDENT, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(MENU_FONT),
        color,
    );
    response.clicked()
}

pub(super) fn draw_sticker_pane(
    ui: &mut Ui,
    state: &mut PickerState,
    options: &PickerOptions<'_>,
    media: &MediaPaneState,
) {
    draw_search_box(ui, state);
    let width = state.effective_width();
    let tile = grid_tile(width);
    // 搜索态（有查询或宿主正在搜索）没有胶囊行，只有结果分组。
    let search_mode = !state.media_query.trim().is_empty() || media.sticker_searching;
    let no_result_text = crate::i18n::tr("NoStickersFound", "ChooseStickerSetNotFound");

    let mut jump_to = None;
    if !search_mode && !media.sticker_groups.is_empty() {
        if let Some(key) = draw_group_chips(ui, state, media) {
            jump_to = Some(group_offset(media, tile, &key));
            state.media_actions.push(MediaAction::OpenGroup { key });
        }
    }

    let loading = media.sticker_searching || (media.loading && media.sticker_groups.is_empty());
    if loading {
        draw_media_empty(ui, width, true, &no_result_text);
        return;
    }
    if !media
        .sticker_groups
        .iter()
        .any(|group| group_cell_count(group) > 0)
    {
        draw_media_empty(ui, width, false, &no_result_text);
        return;
    }

    let content_height = total_height(media, tile);
    let now = Instant::now();
    state.clear_expired_media_scroll_settle(now);
    let viewport_height = ui.available_height().max(0.0);
    if viewport_height <= 0.0 {
        return;
    }
    let max_offset = (content_height - viewport_height).max(0.0);
    // 用户滚轮 / 拖拽介入时立刻放弃胶囊跳转动画，把控制权还给用户。
    let user_scrolling = ui.rect_contains_pointer(ui.max_rect())
        && ui.input(|input| input.smooth_scroll_delta.y.abs() > 0.0);
    if user_scrolling {
        state.media_scroll_anim = None;
    }
    if let Some(target) = jump_to {
        let target = target.clamp(0.0, max_offset);
        // 上一段动画还在跑：从当前应到的位置接着走，避免倒退一帧。
        let from = state
            .media_scroll_anim
            .map(|anim| anim.offset(now).0)
            .unwrap_or(state.media_scroll_offset);
        if (target - from).abs() > 0.5 {
            state.media_scroll_anim = Some(ScrollAnim::new(from, target, now));
        } else {
            state.media_scroll_anim = None;
        }
    }
    let mut forced_offset = None;
    if let Some(anim) = state.media_scroll_anim {
        let (offset, active) = anim.offset(now);
        forced_offset = Some(offset);
        if active {
            ui.ctx().request_repaint();
        } else {
            state.media_scroll_anim = None;
            state.media_scroll_settle_at = Some(now + SCROLL_SETTLE_DELAY);
        }
    }
    // 滚动途中：滚过去的格子只画骨架、不登记可见集合，宿主就不会给它们排下载；
    // 已经在下载的条目不受影响（调度器不取消在飞任务）。
    let scrolling = user_scrolling || state.media_scrolling(now);
    let was_suppressed = state.suppress_media;
    state.suppress_media = scrolling;
    if was_suppressed && !scrolling {
        // settle 这一帧才会回填可见集合；再要一帧让宿主按新视口重新排下载，
        // 否则用户停手后要等下一次鼠标事件才出图。
        ui.ctx().request_repaint();
    }
    let collect = !scrolling;

    let scroll_salt = ("emoji-media-sticker", state.host, search_mode);
    crate::ui::components::touch_scroll::prepare(ui, scroll_salt);
    let mut scroll =
        crate::ui::components::touch_scroll::vertical(scroll_salt).auto_shrink([false, false]);
    if let Some(offset) = forced_offset {
        scroll = scroll.vertical_scroll_offset(offset);
    }
    let mut menu = None;
    let output = scroll.show_viewport(ui, |ui, viewport| {
        // show_viewport 的 viewport 是内容坐标（滚动位置），而 allocate 出来的
        // 矩形是屏幕坐标；两者相减得到内容坐标，虚拟化判定才不会永远判成离屏。
        let origin = ui.cursor().min;
        ui.set_width(width);
        ui.set_height(content_height);
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let context = GroupContext {
            width,
            tile,
            origin,
            viewport,
            renderer: options.media_renderer,
            premium_user: media.premium_user,
            collect,
        };
        let mut visible = VisibleMedia::default();
        let mut y = 0.0;
        for group in &media.sticker_groups {
            let height = group_height(tile, group);
            // 整组离屏：一次占位跳过，不再逐行 allocate（整目录几十组时的卡顿来源）。
            if y + height <= viewport.top() || y >= viewport.bottom() {
                ui.allocate_space(Vec2::new(width, height));
                y += height;
                continue;
            }
            draw_group(ui, state, group, &context, &mut menu, &mut visible);
            y += height;
        }
        // 记下本帧可视范围：宿主下一帧只给这些格子排下载、给这些分组补拉贴纸集。
        if collect {
            state.media_visible_groups = visible.groups;
            state.media_visible_thumbs = visible.thumbs;
            state.media_visible_mains = visible.mains;
        }
        let rest = content_height - y;
        if rest > 0.0 {
            ui.allocate_space(Vec2::new(width, rest));
        }
    });
    let offset = output.state.clamped_offset().y;
    // 拖动 / 滚动条接管了滚动：立即停掉缓动，不和用户抢视口。
    if state.media_scroll_anim.is_some() {
        if let Some(forced) = forced_offset {
            if (offset - forced).abs() > 0.5 {
                state.media_scroll_anim = None;
                state.media_scroll_settle_at = Some(now + SCROLL_SETTLE_DELAY);
            }
        }
    }
    if state.media_scroll_anim.is_none() && (offset - state.media_scroll_offset).abs() > 0.5 {
        state.media_scroll_settle_at = Some(now + SCROLL_SETTLE_DELAY);
    }
    state.media_scroll_offset = offset;
    // 静默期结束时补一帧，才能给停下来的新区域排下载 / 补拉分组。
    if let Some(at) = state.media_scroll_settle_at {
        if at > now {
            ui.ctx().request_repaint_after(at - now);
        }
    }
    if let Some(menu) = menu {
        ui.ctx()
            .data_mut(|data| data.insert_temp(sticker_menu_id(state.host), menu));
    }
    draw_sticker_menu(ui, state);

    // 有「可见」贴纸正在下载时保持重绘，骨架 -> 帧图能及时刷新。
    // 离屏格子不参与：整目录几十个集合都在下载时，按它们驱动重绘等于空转。
    let visible_mains: std::collections::HashSet<i32> =
        state.media_visible_mains.iter().copied().collect();
    let downloading = media.sticker_groups.iter().any(|group| {
        group.stickers.iter().any(|sticker: &StickerContract| {
            visible_mains.contains(&sticker.file_id)
                && (matches!(sticker.cache, MediaCache::Downloading)
                    || matches!(sticker.thumb, MediaCache::Downloading))
        })
    });
    if downloading {
        ui.ctx().request_repaint_after(Duration::from_millis(120));
    }
}
