//! 绘制：面板骨架、分类栏、搜索行、虚拟化网格、单格与尾巴。
//!
//! 只负责画与命中，动作通过 Vec<Action> 交还宿主；皮肤弹层与媒体 pane 在兄弟模块。

use std::time::Instant;

use eframe::egui::{
    self, Align2, Color32, FontId, Id, Order, Pos2, Rect, Sense, Shape, Stroke, Ui, UiBuilder, Vec2,
};

use crate::data::emoji::{self, EmojiCategory, EmojiRef};
use crate::theme;

use crate::ui::components::emoji as emoji_paint;
use crate::ui::components::icons::{self, Icon};

use super::media::{draw_media_tabs, draw_mobile_tabs, paint_skeleton};
use super::media_contract::{MediaAction, MediaPane, MediaPaneState, StickerSetContract};
use super::media_gif::draw_gif_pane;
use super::media_sticker::draw_sticker_pane;
use super::metrics::{
    mobile_sheet_height, placement, Host, Placement, TailSide, CAT_COVER, CAT_EDGE, CAT_GAP,
    CAT_GROUP_HEIGHT, CAT_GROUP_PAD, CAT_LOCK, CAT_PILL, GRID_GLYPH, MAX_PANEL_HEIGHT,
    MEDIA_TABS_HEIGHT, MOBILE_RADIUS, MOBILE_TABS_HEIGHT, PANEL_PADDING, RADIUS, SEARCH_BOX_HEIGHT,
    SEARCH_DEBOUNCE, SEARCH_ROW_HEIGHT, TAIL_HEIGHT, TAIL_WIDTH, TOOLBAR_GLYPH, TOOLBAR_HEIGHT,
};
use super::model::{
    build_rows, grid_pitch, Action, PickerOptions, PickerState, Row, RowKind, RowModel, ScrollAnim,
    SkinPopover, Tile, OPEN_ANIM, SCROLL_SETTLE_DELAY,
};
use super::skin::draw_skin_popover;

/// 右键菜单打开期间的整屏命中面：菜单条目在上层照常命中，菜单外点击被这里接住，
/// 只关闭菜单，不落到下一层面板或页面上。登记顺序必须先于菜单 Area。
pub(super) fn show_popup_catcher(ctx: &egui::Context, id: Id) {
    let viewport = ctx.viewport_rect();
    egui::Area::new(id)
        .fixed_pos(viewport.min)
        .constrain(false)
        .order(Order::Foreground)
        .show(ctx, |ui| {
            ui.allocate_exact_size(viewport.size(), Sense::click());
        });
}

/// Render inline. Actions are returned in occurrence order.
pub fn show(ui: &mut Ui, state: &mut PickerState, options: &PickerOptions<'_>) -> Vec<Action> {
    let width = options
        .panel_size
        .map(|size| size.x)
        .unwrap_or_else(|| state.host.width());
    let height = options.panel_size.map(|size| size.y).unwrap_or_else(|| {
        if state.host.flyout_height() > 0.0 {
            state.host.flyout_height()
        } else {
            ui.available_height().clamp(240.0, MAX_PANEL_HEIGHT)
        }
    });
    show_sized(ui, state, options, Vec2::new(width, height), None, false)
}

/// Render as a foreground overlay with automatic placement and outside-click close.
pub fn show_overlay(
    ctx: &egui::Context,
    state: &mut PickerState,
    options: &PickerOptions<'_>,
) -> Vec<Action> {
    let viewport = ctx.viewport_rect();
    // 移动端（图3）：选择器是贴底的圆角抽屉，铺满可用宽度、贴着窗口底边（输入法
    // 弹起时停在键盘上方）；这一块高度已由 App::ui 预先从页面布局里让出，
    // 输入条停在抽屉上方，和键盘弹起时的行为一致。
    let mobile = options.mobile && matches!(state.host, Host::Composer);
    let placed = if mobile {
        let ime = crate::app_lifecycle::ime_reserved_points(ctx.pixels_per_point());
        let height = mobile_sheet_height(viewport.height(), ime);
        let bottom = (viewport.bottom() - ime).max(viewport.top());
        Placement {
            rect: Rect::from_min_max(
                Pos2::new(viewport.left(), (bottom - height).max(viewport.top())),
                Pos2::new(viewport.right(), bottom),
            ),
            tail: None,
        }
    } else {
        let mut placed = placement(state.host, state.anchor, viewport, options.composer_bounds);
        // 反应选择器（尤其频道里只有几个回应）：面板高度跟内容走，
        // 否则 300 高的固定面板里只排两三行、下面一大片空白。
        // 面板是向上展开的（tail 朝下），所以保持底边不动、从顶部收。
        if matches!(state.host, Host::Reaction { .. }) {
            let content = build_rows(state).height + 16.0;
            let height = content.clamp(96.0, placed.rect.height());
            placed.rect = Rect::from_min_max(
                Pos2::new(placed.rect.left(), placed.rect.bottom() - height),
                placed.rect.max,
            );
        }
        placed
    };
    let id = Id::unique(("emoji-picker-overlay", state.host));
    // 面板打开期间用同层整屏命中面接住外部按压：点外面只关面板，
    // 不再同时触发后面的会话行 / 消息按钮（无色透明，不改现有外观）。
    // 先登记命中面，再登记面板：两者同一 Foreground 栈时面板在上，
    // 面板自己的按钮、贴纸右键菜单和肤色弹层都保持原命中优先级。
    egui::Area::new(id.with("outside_catcher"))
        .fixed_pos(viewport.min)
        .constrain(false)
        .order(Order::Foreground)
        .show(ctx, |ui| {
            ui.allocate_exact_size(viewport.size(), Sense::click());
        });

    let mut actions = Vec::new();
    let pointer = ctx.input(|input| input.pointer.clone());
    if pointer.any_pressed() && state.last_panel_rect.is_some() {
        // 触屏点在 press 帧没有最新悬停位置（latest_pos 为 None），必须用本次
        // 交互坐标；否则面板内点分类/搜索也会被当成「点外面」而关闭。
        if let Some(pos) = pointer.interact_pos() {
            let inside_panel = placed.rect.contains(pos);
            let inside_skin = state
                .skin_popover_rect
                .is_some_and(|rect| rect.contains(pos));
            // 命中面已经接住外部点击（包括触发按钮本身）：这里只负责关面板，
            // 触发按钮不会同帧再次派发 toggle。
            if !inside_panel && !inside_skin {
                actions.push(Action::Close);
            }
        }
    }

    let area = egui::Area::new(id)
        .fixed_pos(placed.rect.min)
        // 位置已经由 placement / 移动端抽屉自己夹在视口内；关掉 Area 的首次 sizing-pass
        // 约束，否则默认 600×400 的初始尺寸会把贴底的抽屉往上顶一帧再落回去。
        .constrain(false)
        .order(Order::Foreground)
        .show(ctx, |ui| {
            actions.extend(show_sized(
                ui,
                state,
                options,
                placed.rect.size(),
                placed.tail,
                mobile,
            ));
        });
    // 展开动画：从回应胶囊的矩形长到最终面板。
    // 面板相对胶囊定位 + 从胶囊尺寸 morph 到面板尺寸；这里用 egui 的 layer 变换实现，
    // 起止矩形插值 → 缩放 + 平移，结束后清掉动画状态。
    if let Some(anim) = state.open_anim {
        let progress =
            (anim.started.elapsed().as_secs_f32() / OPEN_ANIM.as_secs_f32()).clamp(0.0, 1.0);
        if progress >= 1.0 {
            state.open_anim = None;
        } else {
            // ease-out cubic：起步快、收尾稳（与项目其它弹出动画同一手感）。
            let t = 1.0 - (1.0 - progress).powi(3);
            let target = placed.rect;
            let from = anim.from;
            let lerp = |a: f32, b: f32| a + (b - a) * t;
            let rect = Rect::from_min_size(
                Pos2::new(
                    lerp(from.left(), target.left()),
                    lerp(from.top(), target.top()),
                ),
                Vec2::new(
                    lerp(from.width(), target.width()).max(1.0),
                    lerp(from.height(), target.height()).max(1.0),
                ),
            );
            let scale = (rect.width() / target.width().max(1.0)).clamp(0.05, 1.0);
            let translation = rect.min.to_vec2() - target.min.to_vec2() * scale;
            ctx.set_transform_layer(
                area.response.layer_id,
                egui::emath::TSTransform::new(translation, scale),
            );
            ctx.request_repaint();
        }
    }
    actions.dedup_by(|a, b| a == b);
    actions
}

fn show_sized(
    ui: &mut Ui,
    state: &mut PickerState,
    options: &PickerOptions<'_>,
    size: Vec2,
    tail: Option<TailSide>,
    sheet: bool,
) -> Vec<Action> {
    let (panel_rect, _) = ui.allocate_exact_size(size, Sense::hover());
    state.last_panel_rect = Some(panel_rect);
    // 网格 / 分类栏 / 搜索行都按本帧面板实际宽度排：移动端抽屉铺满屏幕（384/411pt 等），
    // 不能再用 Host::Composer 的固定 360pt。
    state.frame_width = size.x;
    let mut panel_ui = ui.new_child(UiBuilder::new().max_rect(panel_rect));
    panel_ui.set_clip_rect(panel_ui.clip_rect().intersect(panel_rect));
    let mut actions = Vec::new();
    let corners = if sheet {
        egui::CornerRadius {
            nw: MOBILE_RADIUS,
            ne: MOBILE_RADIUS,
            sw: 0,
            se: 0,
        }
    } else {
        egui::CornerRadius::same(RADIUS as u8)
    };

    egui::Frame::new()
        .fill(theme::glass_surface())
        .stroke(Stroke::new(1.0, theme::divider()))
        .corner_radius(corners)
        .shadow(theme::glass_shadow())
        .inner_margin(egui::Margin::ZERO)
        .show(&mut panel_ui, |ui| {
            ui.set_width(size.x);
            ui.set_height(size.y);
            ui.spacing_mut().item_spacing = Vec2::ZERO;

            // 贴纸 / GIF 是 Composer 专属 pane；其它 host 不受影响（不画 tab）。
            let media = options
                .media
                .filter(|_| !MediaPaneState::available(state.host).is_empty());
            let pane = media.and_then(|media| media.pane);
            // 移动端抽屉贴到窗口底边：底部悬浮条要给手势条 / 导航栏让出安全区。
            let sheet_safe_bottom = if sheet
                && crate::app_lifecycle::ime_reserved_points(ui.ctx().pixels_per_point()) <= 0.5
            {
                crate::app_lifecycle::system_insets_points(ui.ctx().pixels_per_point()).3
            } else {
                0.0
            };
            // tab 栏在面板底部：正文先占掉它的高度，最后再画 tab 栏。
            let tabs_height = if media.is_some() {
                if sheet {
                    MOBILE_TABS_HEIGHT + sheet_safe_bottom
                } else {
                    MEDIA_TABS_HEIGHT
                }
            } else {
                0.0
            };
            let (body_rect, _) = ui.allocate_exact_size(
                Vec2::new(size.x, (size.y - tabs_height).max(0.0)),
                Sense::hover(),
            );
            let mut body_ui = ui.new_child(UiBuilder::new().max_rect(body_rect));
            body_ui.set_clip_rect(body_ui.clip_rect().intersect(body_rect));
            body_ui.spacing_mut().item_spacing = Vec2::ZERO;
            // 每帧重建可见集合：切走 tab / 面板关掉时旧的可见 key 必须失效，
            // 否则宿主会继续给已经不显示的格子排下载。
            state.media_visible_groups.clear();
            state.media_visible_thumbs.clear();
            state.media_visible_mains.clear();
            state.media_visible_covers.clear();
            match (media, pane) {
                (Some(media), Some(MediaPane::Sticker)) => {
                    draw_sticker_pane(&mut body_ui, state, options, media);
                }
                (Some(media), Some(MediaPane::Gif)) => {
                    draw_gif_pane(&mut body_ui, state, options, media);
                }
                _ => {
                    // Build the row model once per frame and share it between the
                    // toolbar (category offsets) and the virtualized grid.
                    let model = build_rows(state);
                    if sheet {
                        // 移动端（图3）：顶部分类胶囊 → 搜索行 → 网格。
                        if state.shows_toolbar() {
                            actions.extend(draw_toolbar(&mut body_ui, state, options, &model));
                        }
                        if state.shows_search() {
                            actions.extend(draw_search(&mut body_ui, state, options));
                        }
                    } else {
                        if state.shows_search() {
                            actions.extend(draw_search(&mut body_ui, state, options));
                        }
                        if state.shows_toolbar() {
                            actions.extend(draw_toolbar(&mut body_ui, state, options, &model));
                        }
                    }
                    actions.extend(draw_list(&mut body_ui, state, options, &model));
                }
            }
            if media.is_some() {
                if sheet {
                    actions.extend(draw_mobile_tabs(ui, state, pane, sheet_safe_bottom));
                } else {
                    actions.extend(draw_media_tabs(ui, state, pane));
                }
            }
        });

    if let Some(side) = tail {
        paint_tail(ui, side, panel_rect);
    }
    actions.extend(draw_skin_popover(ui.ctx(), state));

    if ui.ctx().input(|input| input.key_pressed(egui::Key::Escape)) {
        if state.skin_popover.take().is_some() {
            state.skin_popover_rect = None;
        } else {
            actions.push(Action::Close);
        }
    }
    actions
}

/// 分类栏：左起 12、圆形 32pt 胶囊、gap 4、底部 1pt 分隔线。
/// 顺序：最近 → 可折叠的内置分类胶囊组 → 自定义 emoji 合集 → 推荐合集。
/// 折叠态只画一个代表胶囊（当前内置分类，否则第一个内置分类）；
/// 正在浏览内置分类时展开成 8 个，选中胶囊用品牌淡底 + 实心字，其余用弱化字色。
fn draw_toolbar(
    ui: &mut Ui,
    state: &mut PickerState,
    options: &PickerOptions<'_>,
    model: &RowModel,
) -> Vec<Action> {
    let mut actions = Vec::new();
    let width = state.effective_width();
    let (bar, _) = ui.allocate_exact_size(Vec2::new(width, TOOLBAR_HEIGHT), Sense::hover());
    ui.painter().line_segment(
        [
            Pos2::new(bar.left(), bar.bottom()),
            Pos2::new(bar.right(), bar.bottom()),
        ],
        Stroke::new(1.0, theme::divider()),
    );

    // 内置分类胶囊组：正在浏览内置分类时展开成 8 个，否则折叠成一个代表胶囊。
    let expanded = !state.category.is_recent();

    let row_rect = Rect::from_min_size(
        Pos2::new(bar.left() + CAT_EDGE, bar.top() + 4.0),
        Vec2::new((width - CAT_EDGE * 2.0).max(0.0), CAT_GROUP_HEIGHT),
    );
    let mut row_ui = ui.new_child(UiBuilder::new().max_rect(row_rect));
    row_ui.set_clip_rect(row_ui.clip_rect().intersect(bar));
    // 这条胶囊行只有横向滚动：让鼠标滚轮的纵向 delta 也用来横向滚动。
    row_ui.style_mut().always_scroll_the_only_direction = true;
    egui::ScrollArea::horizontal()
        .id_salt(("emoji-cats-row", state.host))
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .auto_shrink([false, true])
        .show(&mut row_ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(CAT_GAP, 0.0);
                // 最近：单独一格（时钟胶囊），不属于可折叠的内置分类组。
                draw_category_pill(ui, state, model, EmojiCategory::Recent, &mut actions);
                if expanded {
                    draw_cat_group(ui, state, model, &mut actions);
                } else {
                    draw_collapsed_cats(ui, state, model, &mut actions);
                }
                draw_set_pills(ui, state, options, model);
            });
        });
    actions
}

/// 单个内置分类胶囊：32pt 圆形，选中态品牌淡底 + 实心字，未选中弱化字色。
fn draw_category_pill(
    ui: &mut Ui,
    state: &mut PickerState,
    model: &RowModel,
    category: EmojiCategory,
    actions: &mut Vec<Action>,
) {
    let selected = state.category == category;
    let (pill, response) = ui.allocate_exact_size(Vec2::splat(CAT_PILL), Sense::click());
    if selected {
        ui.painter()
            .rect_filled(pill, egui::CornerRadius::same(16), theme::brand_softer());
    } else if response.hovered() {
        ui.painter()
            .rect_filled(pill, egui::CornerRadius::same(16), theme::hover_bg());
    }
    paint_centered_emoji(
        ui,
        category.glyph(),
        pill,
        TOOLBAR_GLYPH,
        if selected {
            theme::text_primary()
        } else {
            theme::text_muted()
        },
    );
    if response.clicked() {
        focus_category(state, model, category, actions);
    }
}

/// 展开态：8 个内置分类胶囊装进一个浅色胶囊容器。
fn draw_cat_group(
    ui: &mut Ui,
    state: &mut PickerState,
    model: &RowModel,
    actions: &mut Vec<Action>,
) {
    let local: Vec<EmojiCategory> = EmojiCategory::all()
        .iter()
        .copied()
        .filter(|category| !category.is_recent())
        .collect();
    let width = local.len() as f32 * CAT_PILL
        + local.len().saturating_sub(1) as f32 * CAT_GAP
        + CAT_GROUP_PAD * 2.0;
    let (group, _) = ui.allocate_exact_size(Vec2::new(width, CAT_GROUP_HEIGHT), Sense::hover());
    // 容器先画、胶囊随后追加：形状顺序保证胶囊盖在容器上。
    ui.painter().rect_filled(
        group,
        egui::CornerRadius::same((CAT_GROUP_HEIGHT * 0.5) as u8),
        theme::hover_bg(),
    );
    let inner = group.shrink(CAT_GROUP_PAD);
    let mut group_ui = ui.new_child(UiBuilder::new().max_rect(inner));
    group_ui.set_clip_rect(group_ui.clip_rect().intersect(group));
    group_ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(CAT_GAP, 0.0);
        for category in local {
            draw_category_pill(ui, state, model, category, actions);
        }
    });
}

/// 折叠态：只画一个代表胶囊——当前内置分类；正在看「最近」时退回第一个内置分类。
fn draw_collapsed_cats(
    ui: &mut Ui,
    state: &mut PickerState,
    model: &RowModel,
    actions: &mut Vec<Action>,
) {
    let category = if state.category.is_recent() {
        EmojiCategory::SmileysPeople
    } else {
        state.category
    };
    let (pill, response) = ui.allocate_exact_size(Vec2::splat(CAT_PILL), Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(pill, egui::CornerRadius::same(16), theme::hover_bg());
    }
    paint_centered_emoji(
        ui,
        category.glyph(),
        pill,
        TOOLBAR_GLYPH,
        theme::text_muted(),
    );
    if response.clicked() {
        // 点折叠胶囊 = 展开胶囊组：选中内置分类后整组自然展开（见 draw_toolbar 的 expanded）。
        focus_category(state, model, category, actions);
    }
}

/// 自定义 / 推荐 emoji 合集胶囊：圆形封面，画不出来退回标题首字符；
/// 推荐合集在非会员时右下角画 14pt 锁标，非会员点击只提示订阅。
fn draw_set_pills(
    ui: &mut Ui,
    state: &mut PickerState,
    options: &PickerOptions<'_>,
    model: &RowModel,
) {
    let Some(media) = options.media.filter(|_| state.host.allows_custom()) else {
        return;
    };
    let premium_user = media.premium_user;
    for set in &media.custom_emoji_sets {
        draw_set_pill(ui, state, options, model, set, false, premium_user);
    }
    for set in &media.trending_sets {
        draw_set_pill(ui, state, options, model, set, true, premium_user);
    }
    if !media.custom_emoji_sets.is_empty() || !media.trending_sets.is_empty() {
        return;
    }
    // 合集数据还没到、或用户没有合集：退回旧的自定义分组入口，
    // 至少能把网格滚到自定义分组，而不是留一个点不动的空位。
    let Some(start) = model.custom_start.filter(|_| state.host.allows_custom()) else {
        return;
    };
    let (pill, response) = ui.allocate_exact_size(Vec2::splat(CAT_PILL), Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(pill, egui::CornerRadius::same(16), theme::hover_bg());
    }
    icons::paint(
        ui,
        Icon::Star,
        Rect::from_center_size(pill.center(), Vec2::splat(18.0)),
        theme::text_muted(),
    );
    if response.clicked() {
        state.pending_scroll = Some(start);
        state.skin_popover = None;
    }
}

fn draw_set_pill(
    ui: &mut Ui,
    state: &mut PickerState,
    options: &PickerOptions<'_>,
    model: &RowModel,
    set: &StickerSetContract,
    trending: bool,
    premium_user: bool,
) {
    let (pill, response) = ui.allocate_exact_size(Vec2::splat(CAT_PILL), Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(pill, egui::CornerRadius::same(16), theme::hover_bg());
    }
    // 胶囊在横向滚动行里：只有真的画进视口才渲染封面、才给宿主报下载，
    // 离屏合集不再整批入队（这正是「顶部列表没在视口也被下载」的来源）。
    if ui.clip_rect().intersects(pill) {
        paint_set_cover(ui, options, set, pill);
        if let Some(cover) = set.cover.as_ref().filter(|cover| cover.file_id > 0) {
            state.media_visible_covers.push(cover.file_id);
        }
        if trending && !premium_user {
            paint_lock_badge(ui, pill);
        }
    }
    if response.clicked() {
        state.skin_popover = None;
        // 导航不设会员门槛：胶囊只负责把网格滚到该合集 / 让宿主打开合集。
        // 「能不能用某个自定义 emoji」由格子点击时按 Premium 判定（见 draw_tile），
        // 不能用「点导航也要会员」把浏览挡掉。
        if let Some(target) = custom_group_offset(model, &set.title) {
            // 已装进网格的合集：滚到同名分组。
            state.pending_scroll = Some(target);
        } else {
            // 还没装到本地网格：交给宿主按集合 id 打开。
            state
                .media_actions
                .push(MediaAction::OpenStickerSet { set_id: set.id });
        }
    }
}

/// 合集封面：先让宿主渲染真实封面；渲染不了退回标题首字符（款兜底）
/// 标题为空时退回集合代表 emoji，最后退回星标，不留空胶囊。
fn paint_set_cover(ui: &Ui, options: &PickerOptions<'_>, set: &StickerSetContract, pill: Rect) {
    let cover_rect = Rect::from_center_size(pill.center(), Vec2::splat(CAT_COVER));
    let painted = match (options.media_renderer, set.cover.as_ref()) {
        (Some(renderer), Some(cover)) => renderer.paint_sticker(ui, cover, cover_rect),
        _ => false,
    };
    if painted {
        return;
    }
    let color = theme::text_muted();
    if let Some(letter) = set.title.chars().next() {
        ui.painter().text(
            pill.center(),
            Align2::CENTER_CENTER,
            letter.to_string(),
            FontId::proportional(13.0),
            color,
        );
    } else if !set.emoji.is_empty() {
        paint_centered_emoji(ui, &set.emoji, pill, TOOLBAR_GLYPH, color);
    } else {
        icons::paint(
            ui,
            Icon::Star,
            Rect::from_center_size(pill.center(), Vec2::splat(16.0)),
            color,
        );
    }
}

/// 推荐合集右下角的会员锁标：14pt 半透明黑底 + 白色锁图标。
fn paint_lock_badge(ui: &Ui, pill: Rect) {
    let badge = Rect::from_min_size(
        Pos2::new(
            pill.right() - CAT_LOCK + 2.0,
            pill.bottom() - CAT_LOCK + 2.0,
        ),
        Vec2::splat(CAT_LOCK),
    );
    ui.painter().circle_filled(
        badge.center(),
        CAT_LOCK * 0.5,
        Color32::from_black_alpha(140),
    );
    icons::paint(ui, Icon::Lock, badge.shrink(2.0), Color32::WHITE);
}

/// 选中内置分类并滚到它的区块（沿用原分类栏的滚动逻辑）。
fn focus_category(
    state: &mut PickerState,
    model: &RowModel,
    category: EmojiCategory,
    actions: &mut Vec<Action>,
) {
    if let Some((_, target)) = model
        .category_starts
        .iter()
        .find(|(value, _)| *value == category)
    {
        state.category = category;
        state.pending_scroll = Some(*target);
        state.skin_popover = None;
        actions.push(Action::Category { category });
    }
}

/// 自定义分组标题在行模型里的纵偏移（只在自定义区块内匹配，避免撞上内置分类标题）。
fn custom_group_offset(model: &RowModel, title: &str) -> Option<f32> {
    let start = model.custom_start?;
    let mut y = 0.0;
    for row in &model.rows {
        if y >= start - 0.5 {
            if let RowKind::Title(value) = &row.kind {
                if value == title {
                    return Some(y);
                }
            }
        }
        y += row.height;
    }
    None
}
/// 搜索框：区高 48（pt-2 pb-1 + 36pt 输入框）、圆角 8、
/// 12pt 内边距、16pt 放大镜、14pt 文本，有内容时右侧出现清除钮。
fn draw_search(ui: &mut Ui, state: &mut PickerState, options: &PickerOptions<'_>) -> Vec<Action> {
    let mut actions = Vec::new();
    let width = state.effective_width();
    // 移动端搜索框是更圆润的高胶囊；桌面保持 48 高 / 36 框 / 8 圆角。
    let (row_h, box_h, top, radius) = if options.mobile {
        (52.0, 38.0, 7.0, 19)
    } else {
        (SEARCH_ROW_HEIGHT, SEARCH_BOX_HEIGHT, 8.0, 8)
    };
    let (row, _) = ui.allocate_exact_size(Vec2::new(width, row_h), Sense::hover());
    let box_rect = Rect::from_min_size(
        Pos2::new(row.left() + 12.0, row.top() + top),
        Vec2::new(width - 24.0, box_h),
    );
    ui.painter().rect_filled(
        box_rect,
        egui::CornerRadius::same(radius),
        theme::glass_surface_active(),
    );
    let icon_rect = Rect::from_center_size(
        Pos2::new(box_rect.left() + 12.0 + 8.0, box_rect.center().y),
        Vec2::splat(16.0),
    );
    icons::paint(ui, Icon::Search, icon_rect, theme::text_muted());

    let has_query = !state.query.is_empty();
    let clear_width = if has_query { 16.0 + 8.0 } else { 0.0 };
    let edit_rect = Rect::from_min_max(
        Pos2::new(icon_rect.right() + 8.0, box_rect.top() + 6.0),
        Pos2::new(
            box_rect.right() - 12.0 - clear_width,
            box_rect.bottom() - 6.0,
        ),
    );
    let mut edit_ui = ui.new_child(UiBuilder::new().max_rect(edit_rect));
    edit_ui.set_clip_rect(edit_ui.clip_rect().intersect(box_rect));
    let response = edit_ui.add(
        egui::TextEdit::singleline(&mut state.query)
            .id_salt(("emoji-search", state.host))
            .font(egui::FontId::proportional(14.0))
            .text_color(theme::text_primary())
            .frame(egui::Frame::new())
            .margin(egui::Margin::ZERO)
            .align(Align2::LEFT_CENTER)
            .desired_width(edit_rect.width())
            .hint_text(crate::i18n::tr(
                "emojiPanel.search",
                "own.common.search_emoji",
            )),
    );
    if response.changed() {
        state.generation = state.generation.wrapping_add(1).max(1);
        state.query_changed_at = (!state.query.trim().is_empty()).then(Instant::now);
        state.search_results = None;
        state.skin_popover = None;
        state.scroll_offset = 0.0;
        state.pending_scroll = Some(0.0);
    }
    if has_query {
        let clear_rect = Rect::from_center_size(
            Pos2::new(box_rect.right() - 12.0 - 8.0, box_rect.center().y),
            Vec2::splat(16.0),
        );
        let clear = ui.interact(
            clear_rect,
            Id::unique(("emoji-search-clear", state.host)),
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
            state.query.clear();
            state.generation = state.generation.wrapping_add(1).max(1);
            state.query_changed_at = None;
            state.search_results = None;
            state.skin_popover = None;
            state.scroll_offset = 0.0;
            state.pending_scroll = Some(0.0);
        }
    }

    if let Some(changed) = state.query_changed_at {
        if changed.elapsed() >= SEARCH_DEBOUNCE {
            state.query_changed_at = None;
            actions.push(Action::Search {
                generation: state.generation,
                query: state.query.trim().to_owned(),
            });
        }
    }
    actions
}

fn draw_list(
    ui: &mut Ui,
    state: &mut PickerState,
    options: &PickerOptions<'_>,
    model: &RowModel,
) -> Vec<Action> {
    let mut actions = Vec::new();
    let width = state.effective_width();
    let available = ui.available_height().max(0.0);
    if available <= 0.0 {
        return actions;
    }
    let now = Instant::now();
    state.clear_expired_scroll_settle(now);
    let max_offset = (model.height - available).max(0.0);
    // 用户滚轮 / 拖拽介入时立刻放弃跳转动画，把控制权还给用户。
    let user_scrolling = ui.rect_contains_pointer(ui.max_rect())
        && ui.input(|input| input.smooth_scroll_delta.y.abs() > 0.0);
    if user_scrolling {
        state.scroll_anim = None;
    }
    if let Some(target) = state.pending_scroll.take() {
        let target = target.clamp(0.0, max_offset);
        // 上一段动画还在跑：从它此刻本该处在的位置接着走，不倒退一帧。
        let from = state
            .scroll_anim
            .map(|anim| anim.offset(now).0)
            .unwrap_or(state.scroll_offset);
        if (target - from).abs() > 0.5 {
            state.scroll_anim = Some(ScrollAnim::new(from, target, now));
        } else {
            state.scroll_anim = None;
        }
    }
    let mut forced_offset = None;
    if let Some(anim) = state.scroll_anim {
        let (offset, active) = anim.offset(now);
        forced_offset = Some(offset);
        if active {
            ui.ctx().request_repaint();
        } else {
            state.scroll_anim = None;
            state.scroll_settle_at = Some(now + SCROLL_SETTLE_DELAY);
        }
    }
    // 滚动途中：滚过去的格子只画骨架，不渲染自定义表情、不登记缺失，
    // 宿主因此不会为「只是路过」的区域提交下载。
    let was_suppressed = state.suppress_media;
    state.suppress_media = user_scrolling || state.scrolling(now);
    if was_suppressed && !state.suppress_media {
        // 停下来的这一帧会回填可见格子；再要一帧，让 App 的 sync 按新视口排下载。
        ui.ctx().request_repaint();
    }

    let scroll_salt = ("emoji-picker-grid", state.host, state.generation);
    crate::ui::components::touch_scroll::prepare(ui, scroll_salt);
    let mut scroll = crate::ui::components::touch_scroll::vertical(scroll_salt)
        .auto_shrink([false, false])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded);
    if let Some(offset) = forced_offset {
        scroll = scroll.vertical_scroll_offset(offset);
    }

    let output = scroll.show_viewport(ui, |ui, viewport| {
        ui.set_width(width);
        ui.set_height(model.height);
        ui.spacing_mut().item_spacing = Vec2::ZERO;

        // 只布局与可见区域相交的行：完整目录有 200+ 行、近 1800 个格子，
        // 每帧全量布局（含 interact / 文字排版）会让选择器明显卡顿。
        // 视口外的行用一次 spacer 跳过，滚动几何保持不变。
        let mut top = 0.0;
        let mut first = model.rows.len();
        for (index, row) in model.rows.iter().enumerate() {
            if top + row.height > viewport.top() {
                first = index;
                break;
            }
            top += row.height;
        }
        if first > 0 {
            ui.allocate_space(Vec2::new(width, top));
        }
        let mut bottom = top;
        for (index, row) in model.rows.iter().enumerate().skip(first) {
            if bottom >= viewport.bottom() {
                break;
            }
            draw_row(ui, state, options, row, index, &mut actions);
            bottom += row.height;
        }
        let rest = model.height - bottom;
        if rest > 0.0 {
            ui.allocate_space(Vec2::new(width, rest));
        }
    });

    let offset = output.state.clamped_offset().y;
    // 拖动 / 滚动条把偏移从缓动轨迹上拿走了：停掉动画，下一帧别再拉回来。
    if state.scroll_anim.is_some() {
        if let Some(forced) = forced_offset {
            if (offset - forced).abs() > 0.5 {
                state.scroll_anim = None;
                state.scroll_settle_at = Some(now + SCROLL_SETTLE_DELAY);
            }
        }
    }
    // 用户手动滚动（非动画帧）：静默期不断后推，停下 140ms 后才恢复加载。
    if state.scroll_anim.is_none() && (offset - state.scroll_offset).abs() > 0.5 {
        state.scroll_settle_at = Some(now + SCROLL_SETTLE_DELAY);
    }
    state.scroll_offset = offset;
    state.content_height = output.content_size.y;
    state.viewport_height = output.inner_rect.height();

    if state.query.trim().is_empty() && state.host.allows_custom() && !state.suppress_media {
        let max_offset = (state.content_height - state.viewport_height).max(0.0);
        if options.load_more && state.scroll_offset + 48.0 >= max_offset {
            actions.push(Action::LoadMore);
        }
    }
    // 静默期结束时必须再跑一帧，才能给停下来的新区域排下载 / 补拉。
    if let Some(at) = state.scroll_settle_at {
        if at > now {
            ui.ctx().request_repaint_after(at - now);
        }
    }
    actions
}

fn draw_row(
    ui: &mut Ui,
    state: &mut PickerState,
    options: &PickerOptions<'_>,
    row: &Row,
    index: usize,
    actions: &mut Vec<Action>,
) {
    let width = state.effective_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, row.height), Sense::hover());
    let mut row_ui = ui.new_child(UiBuilder::new().max_rect(rect));
    // 必须与父级裁剪区取交集：直接覆盖会把 ScrollArea 的裁剪区丢掉，
    // 滚出面板的行会画到面板外（盖住搜索栏 / 超出窗口）。
    row_ui.set_clip_rect(row_ui.clip_rect().intersect(rect));
    row_ui.spacing_mut().item_spacing = Vec2::ZERO;

    match &row.kind {
        RowKind::Clear => {
            let pitch = grid_pitch(width);
            let tile = Tile {
                value: EmojiRef::Unicode(String::new()),
                skin: false,
            };
            draw_tile(
                &mut row_ui,
                state,
                options,
                &tile,
                Rect::from_min_size(
                    Pos2::new(rect.left() + PANEL_PADDING, rect.top()),
                    Vec2::splat(pitch),
                ),
                Id::unique(("emoji-clear-status", state.host)),
                true,
                actions,
            );
        }
        RowKind::Title(title) => {
            // `.sp-emoji-block-title`：11pt、500 字重、灰 90%、左侧 4pt 内边距。
            row_ui.painter().text(
                Pos2::new(rect.left() + PANEL_PADDING + 4.0, rect.center().y),
                Align2::LEFT_CENTER,
                title,
                FontId::proportional(11.0),
                theme::text_faint(),
            );
        }
        RowKind::Notice(text) => {
            // 空态整行居中、text-sm、灰色（`py-6 col-span-full`）。
            row_ui.painter().text(
                Pos2::new(rect.center().x, rect.center().y),
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(13.0),
                theme::text_faint(),
            );
        }
        RowKind::Empty => {
            row_ui.painter().text(
                Pos2::new(rect.left() + 10.0, rect.center().y),
                Align2::LEFT_CENTER,
                crate::i18n::tr("NoEmojiFound", "NoEmojiFound"),
                FontId::proportional(13.0),
                theme::text_faint(),
            );
        }
        RowKind::Items(tiles) => {
            let pitch = grid_pitch(width);
            let content_rect = Rect::from_min_size(
                rect.min + Vec2::new(PANEL_PADDING, 0.0),
                Vec2::new(width - PANEL_PADDING * 2.0, pitch),
            );
            let mut grid_ui = row_ui.new_child(UiBuilder::new().max_rect(content_rect));
            grid_ui.set_clip_rect(grid_ui.clip_rect().intersect(content_rect));
            grid_ui.horizontal(|ui| {
                ui.set_width(content_rect.width());
                ui.set_height(pitch);
                for (cell, tile) in tiles.iter().enumerate() {
                    let (tile_rect, _) = ui.allocate_exact_size(Vec2::splat(pitch), Sense::hover());
                    // 同一个 emoji 会同时出现在「最近使用」和它的分类里，
                    // 只按 emoji 值取 Id 会撞车（egui 会在界面上画红色
                    // “First/Second use of widget ID …” 警告），所以把
                    // 行号、列号一起算进 Id。
                    let id = Id::unique(("emoji-tile", state.host, index, cell));
                    draw_tile(ui, state, options, tile, tile_rect, id, false, actions);
                }
            });
        }
    }
}

fn draw_tile(
    ui: &mut Ui,
    state: &mut PickerState,
    options: &PickerOptions<'_>,
    tile: &Tile,
    rect: Rect,
    id: Id,
    clear: bool,
    actions: &mut Vec<Action>,
) {
    let response = ui.interact(rect, id, Sense::click());
    let selected = clear.then(|| state.selected.is_empty()).unwrap_or_else(|| {
        state
            .selected
            .iter()
            .any(|value| same_emoji(value, &tile.value))
    });

    if response.hovered() || selected {
        ui.painter().rect_filled(
            rect.shrink(2.0),
            egui::CornerRadius::same(6),
            if selected {
                theme::brand_softer()
            } else {
                theme::hover_bg()
            },
        );
    }

    if clear {
        icons::paint(
            ui,
            Icon::Ban,
            Rect::from_center_size(rect.center(), Vec2::splat(22.0)),
            theme::text_muted(),
        );
    } else {
        match &tile.value {
            EmojiRef::Unicode(text) => {
                if matches!(state.host, Host::Reaction { .. }) {
                    // 反应面板只画 TGS 动画：加载中画骨架（不再留空白格）。
                    // paint_reaction_anim 会登记缺失，宿主下一帧发 getEmojiReaction；
                    // 只有 TDLib 明确没有该 emoji 的动画时才退回静态字形。
                    let media = Rect::from_center_size(rect.center(), Vec2::splat(GRID_GLYPH));
                    if !crate::ui::components::emoji::paint_reaction_anim(ui, text, media) {
                        if crate::ui::components::emoji::reaction_anim_unavailable(text) {
                            paint_centered_emoji(ui, text, rect, GRID_GLYPH, Color32::WHITE);
                        } else {
                            paint_skeleton(ui, rect.shrink(3.0));
                        }
                    }
                } else {
                    paint_centered_emoji(ui, text, rect, GRID_GLYPH, Color32::WHITE);
                }
            }
            EmojiRef::Custom(id) => {
                // 滚动途中用「冻结缓存」：已加载的继续清晰，未加载的保持骨架；
                // 不登记缺失、不排下载、TGS 不推进动画。
                let item = state
                    .custom_groups
                    .iter()
                    .flat_map(|group| group.emoji.iter())
                    .find(|item| item.id == *id)
                    .cloned()
                    .unwrap_or_else(|| super::metrics::CustomEmoji::new(*id, "★"));
                let painted = match options.custom_renderer {
                    Some(renderer) if state.suppress_media => {
                        renderer.paint_cached(ui, &item, rect.shrink(4.0))
                    }
                    Some(renderer) => renderer.paint(ui, &item, rect.shrink(4.0)),
                    None => false,
                };
                if !painted {
                    // 面板格子未就绪 -> 骨架；不拿 fallback 字形顶替（内联文本才保留字形）。
                    paint_skeleton(ui, rect.shrink(3.0));
                }
            }
        }
    }

    if response.clicked() {
        state.skin_popover_rect = None;
        // 自定义 emoji 是会员内容：非会员发不出去（TDLib 会拒绝），只提示订阅，
        // 不插入输入框、也不发送。
        let premium_blocked = matches!(&tile.value, EmojiRef::Custom(_))
            && options.media.is_some_and(|media| !media.premium_user);
        if premium_blocked {
            state.media_actions.push(MediaAction::PremiumRequired);
        } else if clear {
            actions.push(Action::ClearStatus { host: state.host });
            actions.push(Action::Close);
        } else if tile.skin && state.skin_tone == 0 {
            if let EmojiRef::Unicode(text) = &tile.value {
                state.skin_popover = Some(SkinPopover {
                    emoji: emoji::strip_skin_tone(text),
                    anchor: rect,
                });
            }
        } else {
            let value = if tile.skin {
                if let EmojiRef::Unicode(text) = &tile.value {
                    state.selected_value(text, true)
                } else {
                    tile.value.clone()
                }
            } else {
                tile.value.clone()
            };
            state.remember(value.clone());
            actions.push(Action::Select {
                host: state.host,
                value,
            });
            if !matches!(state.host, Host::Composer) {
                actions.push(Action::Close);
            }
        }
    }
}

fn same_emoji(a: &EmojiRef, b: &EmojiRef) -> bool {
    match (a, b) {
        (EmojiRef::Custom(a), EmojiRef::Custom(b)) => a == b,
        (EmojiRef::Unicode(a), EmojiRef::Unicode(b)) => {
            emoji::strip_skin_tone(a) == emoji::strip_skin_tone(b)
        }
        _ => false,
    }
}

pub(super) fn paint_centered_emoji(ui: &Ui, text: &str, rect: Rect, size: f32, color: Color32) {
    // 摆位口径统一收在 emoji::paint_centered：它按 CBDT 的 horiBearingY 反解行顶，
    // 保证位图（不只是行框）在格子里居中；这里不要再自己乘 1.22 / 减 0.08。
    let size = size.max(8.0);
    if !emoji_paint::paint_centered(ui, rect, text, size, color) {
        // 拿不到位图锚点（极少见）：退回按行顶画，位置至少不会跳到别处。
        let measured = emoji_paint::measure_text(ui, text, size);
        emoji_paint::paint_text(
            ui,
            Pos2::new(
                rect.center().x - measured / 2.0,
                rect.center().y - size * 0.5,
            ),
            text,
            size,
            color,
        );
    }
}

fn paint_tail(ui: &Ui, side: TailSide, panel: Rect) {
    let x = panel.center().x;
    let (a, b, tip) = match side {
        TailSide::Down => (
            Pos2::new(x - TAIL_WIDTH / 2.0, panel.bottom() - 1.0),
            Pos2::new(x + TAIL_WIDTH / 2.0, panel.bottom() - 1.0),
            Pos2::new(x, panel.bottom() + TAIL_HEIGHT),
        ),
        TailSide::Up => (
            Pos2::new(x - TAIL_WIDTH / 2.0, panel.top() + 1.0),
            Pos2::new(x + TAIL_WIDTH / 2.0, panel.top() + 1.0),
            Pos2::new(x, panel.top() - TAIL_HEIGHT),
        ),
    };
    ui.painter().add(Shape::convex_polygon(
        vec![a, b, tip],
        theme::glass_surface(),
        Stroke::new(1.0, theme::divider()),
    ));
}
