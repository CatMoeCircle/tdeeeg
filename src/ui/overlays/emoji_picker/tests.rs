//! 单元测试：宿主契约、弹层定位、行模型、皮肤弹层与媒体 pane 的 headless 渲染。
//!
//! 用 egui::Context 直接跑 show / show_overlay，断言对外的动作序列。

use std::time::{Duration, Instant};

use eframe::egui::{self, Pos2, Rect, Ui, Vec2};

use crate::data::emoji::{self, EmojiCategory, EmojiRef};

use super::media::{media_pane_tabs, pane_tab_content};
use super::media_contract::{
    GifContract, MediaAction, MediaCache, MediaFormat, MediaPane, MediaPaneState,
    MediaTileRenderer, StickerContract,
};
use super::model::{build_rows, grid_pitch, RowKind, ScrollAnim};
use super::*;

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect::from_min_size(Pos2::new(x, y), Vec2::new(width, height))
}

#[test]
fn host_contracts_match_four_surfaces() {
    assert_eq!(Host::Composer.width(), 360.0);
    assert_eq!(Host::Composer.flyout_height(), 420.0);
    assert_eq!(Host::Status.flyout_height(), 320.0);
    assert_eq!(Host::Reaction { message_id: 7 }.flyout_height(), 300.0);
    assert_eq!(Host::Folder.flyout_height(), 360.0);
    assert!(Host::Composer.shows_toolbar());
    assert!(Host::Folder.shows_toolbar());
    assert!(!Host::Status.shows_toolbar());
    assert!(!Host::Reaction { message_id: 7 }.shows_toolbar());
    assert!(!Host::Status.allows_static());
    assert!(Host::Status.allows_custom());
    assert!(!Host::Folder.allows_custom());
    assert!(Host::Folder.allows_static());
    for host in [
        Host::Composer,
        Host::Status,
        Host::Reaction { message_id: 1 },
        Host::Folder,
    ] {
        assert_eq!(host.columns(), 8);
    }
}

#[test]
fn composer_fills_chat_body_from_bottom_right() {
    let viewport = rect(0.0, 0.0, 1100.0, 760.0);
    let body = rect(280.0, 60.0, 800.0, 680.0);
    let placed = placement(Host::Composer, None, viewport, Some(body));
    assert_eq!(placed.rect.width(), 360.0);
    assert!((placed.rect.right() - (body.right() - 12.0)).abs() < 0.01);
    assert!((placed.rect.bottom() - (body.bottom() - 8.0)).abs() < 0.01);
    assert!(placed.rect.height() <= MAX_PANEL_HEIGHT);
    assert_eq!(placed.tail, None);
}

/// 受限频道：选择器只平铺允许的反应，没有「最近」/ 分类 / 自定义。
#[test]
fn restricted_reaction_picker_is_a_flat_grid_only() {
    use super::model::build_rows;

    let mut state = PickerState::new(Host::Reaction { message_id: 9 });
    state.set_allowed_reactions(Some(vec!["👍".to_string(), "🔥".to_string()]));
    // 即使有自定义 emoji 数据与最近使用，受限模式也不应把它们画出来。
    state.set_custom_groups(vec![CustomEmojiGroup {
        title: "动态".to_string(),
        emoji: vec![CustomEmoji::new(1, "a")],
    }]);
    state.set_recent(vec![crate::data::emoji::EmojiRef::Unicode(
        "😁".to_string(),
    )]);

    let rows = build_rows(&state);
    // 只有一格（两个 emoji 同排），没有标题行。
    let titles = rows
        .rows
        .iter()
        .filter(|row| matches!(row.kind, super::model::RowKind::Title(_)))
        .count();
    assert_eq!(titles, 0, "受限模式不应有分类标题");
    assert!(
        rows.custom_start.is_none(),
        "受限模式不应有自定义 emoji 分组"
    );
    let items: usize = rows
        .rows
        .iter()
        .map(|row| match &row.kind {
            super::model::RowKind::Items(tiles) => tiles.len(),
            _ => 0,
        })
        .sum();
    assert_eq!(items, 2, "只画允许的两个反应");
}

/// 频道（allow_custom_emoji=false）：自定义 emoji 分组与自定义格子都不出现。
#[test]
fn channel_hides_custom_emoji_reactions() {
    use super::model::build_rows;

    let mut state = PickerState::new(Host::Reaction { message_id: 9 });
    state.allow_custom_emoji = Some(false);
    state.set_custom_groups(vec![CustomEmojiGroup {
        title: "动态".to_string(),
        emoji: vec![CustomEmoji::new(1, "a")],
    }]);

    assert!(!state.allows_custom_emoji());
    assert!(!state.allows(&crate::data::emoji::EmojiRef::Custom(1)));
    let rows = build_rows(&state);
    assert!(rows.custom_start.is_none(), "频道不应出现自定义 emoji 分组");
}

/// 会话限定了反应集时，picker 只能选允许的 emoji（频道语境）。
#[test]
fn reaction_picker_respects_the_chat_allowed_set() {
    use crate::data::emoji::EmojiRef;

    let mut state = PickerState::new(Host::Reaction { message_id: 7 });
    // 不限制：任意 emoji 都能选。
    assert!(state.allows(&EmojiRef::Unicode("🤔".to_string())));

    state.set_allowed_reactions(Some(vec!["👍".to_string(), "🔥".to_string()]));
    assert!(state.allows(&EmojiRef::Unicode("👍".to_string())));
    assert!(state.allows(&EmojiRef::Unicode("🔥".to_string())));
    assert!(
        !state.allows(&EmojiRef::Unicode("🤔".to_string())),
        "频道未允许的 emoji 不能选"
    );
    // 自定义 emoji 不在限定集里（TDLib some 列表只列 ReactionType）。
    assert!(!state.allows(&EmojiRef::Custom(42)));

    // 其它 host 不受反应集影响（输入框 / 资料状态 / 分组图标）。
    let mut composer = PickerState::new(Host::Composer);
    composer.set_allowed_reactions(Some(vec!["👍".to_string()]));
    assert!(composer.allows(&EmojiRef::Unicode("🤔".to_string())));
}

#[test]
fn reaction_prefers_above_and_clamps_to_viewport() {
    let viewport = rect(0.0, 0.0, 800.0, 600.0);
    let placed = placement(
        Host::Reaction { message_id: 42 },
        Some(rect(390.0, 300.0, 20.0, 20.0)),
        viewport,
        None,
    );
    assert_eq!(placed.tail, Some(TailSide::Down));
    assert!(placed.rect.bottom() <= 308.0);
    assert!(viewport.contains(placed.rect.min));
    assert!(viewport.contains(placed.rect.max));

    let near_top = placement(
        Host::Reaction { message_id: 42 },
        Some(rect(390.0, 10.0, 20.0, 20.0)),
        viewport,
        None,
    );
    assert_eq!(near_top.tail, Some(TailSide::Up));
    assert!(near_top.rect.top() >= 8.0);
}

#[test]
fn grid_is_exactly_eight_columns() {
    for width in [300.0, 360.0] {
        let pitch = grid_pitch(width);
        assert!(pitch >= 24.0);
        assert!((pitch * COLUMNS as f32 - (width - PANEL_PADDING * 2.0)).abs() < 0.01);
    }
}

#[test]
fn rows_chunk_at_eight_and_track_category_starts() {
    let mut state = PickerState::new(Host::Composer);
    state.set_recent([
        EmojiRef::Unicode("😀".to_owned()),
        EmojiRef::Unicode("🐻".to_owned()),
    ]);
    state.set_custom_groups(vec![CustomEmojiGroup {
        title: "Pack".to_owned(),
        emoji: (1..=10)
            .map(|id| CustomEmoji::new(id, format!("custom-{id}")))
            .collect(),
    }]);
    let model = build_rows(&state);
    for row in &model.rows {
        if let RowKind::Items(tiles) = &row.kind {
            assert!(!tiles.is_empty());
            assert!(tiles.len() <= COLUMNS);
        }
    }
    assert!(model
        .category_starts
        .iter()
        .any(|(category, _)| *category == EmojiCategory::Recent));
    assert!(model.custom_start.is_some());
    assert!(model.height > 0.0);
}

#[test]
fn status_and_folder_filter_incompatible_values() {
    let mut status = PickerState::new(Host::Status);
    status.set_recent([
        EmojiRef::Unicode("😀".to_owned()),
        EmojiRef::Custom(9),
        EmojiRef::Custom(9),
    ]);
    assert_eq!(status.recent, vec![EmojiRef::Custom(9)]);
    let rows = build_rows(&status);
    assert!(matches!(rows.rows[0].kind, RowKind::Clear));

    let mut folder = PickerState::new(Host::Folder);
    folder.set_recent([EmojiRef::Custom(9), EmojiRef::Unicode("😀".to_owned())]);
    folder.set_custom_groups(vec![CustomEmojiGroup {
        title: "Pack".to_owned(),
        emoji: vec![CustomEmoji::new(9, "custom")],
    }]);
    assert_eq!(folder.recent, vec![EmojiRef::Unicode("😀".to_owned())]);
    assert!(build_rows(&folder).custom_start.is_none());
}

#[test]
fn query_generation_rejects_stale_remote_results() {
    let mut state = PickerState::new(Host::Composer);
    state.set_query("smile");
    let generation = state.generation;
    state.apply_search_results(SearchResults {
        generation,
        unicode: vec![EmojiRef::Unicode("😀".to_owned())],
        custom: Vec::new(),
    });
    assert!(state.search_results.is_some());
    state.set_query("heart");
    assert!(state.search_results.is_none());
    state.apply_search_results(SearchResults {
        generation,
        unicode: Vec::new(),
        custom: Vec::new(),
    });
    assert!(state.search_results.is_none());
    assert_eq!(state.scroll_offset, 0.0);
    assert_eq!(state.pending_scroll, Some(0.0));
}

#[test]
fn recent_is_deduplicated_newest_first_and_capped() {
    let mut state = PickerState::new(Host::Composer);
    state.remember(EmojiRef::Unicode("😀".to_owned()));
    state.remember(EmojiRef::Unicode("🐻".to_owned()));
    state.remember(EmojiRef::Unicode("😀".to_owned()));
    assert_eq!(
        state.recent,
        vec![
            EmojiRef::Unicode("😀".to_owned()),
            EmojiRef::Unicode("🐻".to_owned()),
        ]
    );
    for id in 1..=(MAX_RECENT as i64 + 5) {
        state.remember(EmojiRef::Custom(id));
    }
    assert_eq!(state.recent.len(), MAX_RECENT);
    assert_eq!(state.recent[0], EmojiRef::Custom(MAX_RECENT as i64 + 5));
}

#[test]
fn skin_tone_selection_uses_shared_data_helper() {
    let mut state = PickerState::new(Host::Composer);
    state.skin_tone = 3;
    let value = state.selected_value("👍", true);
    assert_eq!(value, EmojiRef::Unicode(emoji::with_skin_tone("👍", 3)));
    assert_eq!(
        state.selected_value("❤️", false),
        EmojiRef::Unicode("❤️".to_owned())
    );
}

#[test]
fn all_hosts_render_headlessly_with_expected_panel_size() {
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let options = PickerOptions {
        panel_size: Some(Vec2::new(360.0, 360.0)),
        ..Default::default()
    };
    for host in [
        Host::Composer,
        Host::Status,
        Host::Reaction { message_id: 5 },
        Host::Folder,
    ] {
        let mut state = PickerState::new(host);
        state.set_recent([EmojiRef::Custom(1)]);
        state.set_custom_groups(vec![CustomEmojiGroup {
            title: "Pack".to_owned(),
            emoji: vec![CustomEmoji::new(1, "custom")],
        }]);
        let mut actions = Vec::new();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            actions = show(ui, &mut state, &options);
        });
        output.textures_delta.clear();
        assert!(actions.is_empty());
        let panel = state.last_panel_rect.expect("panel should be allocated");
        assert!((panel.width() - 360.0).abs() < 0.01);
        assert!((panel.height() - 360.0).abs() < 0.01);
        assert!(state.content_height > 0.0);
    }
}

#[test]
fn overlay_closes_on_escape_and_outside_click() {
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let mut state = PickerState::new(Host::Status).with_anchor(rect(300.0, 100.0, 24.0, 24.0));
    let options = PickerOptions::default();

    let mut input = egui::RawInput::default();
    input.screen_rect = Some(rect(0.0, 0.0, 800.0, 600.0));
    input.events.push(egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: Some(egui::Key::Escape),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    let mut actions = Vec::new();
    let mut output = ctx.run_ui(input, |ui| {
        actions = show_overlay(ui.ctx(), &mut state, &options);
    });
    output.textures_delta.clear();
    assert!(actions.contains(&Action::Close));

    let mut input = egui::RawInput::default();
    input.screen_rect = Some(rect(0.0, 0.0, 800.0, 600.0));
    input
        .events
        .push(egui::Event::PointerMoved(Pos2::new(10.0, 10.0)));
    input.events.push(egui::Event::PointerButton {
        pos: Pos2::new(10.0, 10.0),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    let mut actions = Vec::new();
    let mut output = ctx.run_ui(input, |ui| {
        actions = show_overlay(ui.ctx(), &mut state, &options);
    });
    output.textures_delta.clear();
    assert!(actions.contains(&Action::Close));
}

struct CountingRenderer {
    stickers: std::cell::Cell<usize>,
    gifs: std::cell::Cell<usize>,
}

impl MediaTileRenderer for CountingRenderer {
    fn paint_sticker(&self, _ui: &Ui, _sticker: &StickerContract, _rect: Rect) -> bool {
        self.stickers.set(self.stickers.get() + 1);
        true
    }

    fn paint_gif(&self, _ui: &Ui, _gif: &GifContract, _rect: Rect) -> bool {
        self.gifs.set(self.gifs.get() + 1);
        true
    }
}

fn media_sticker(file_id: i32, cache: MediaCache) -> StickerContract {
    StickerContract {
        set_id: 1,
        file_id,
        emoji: "😀".into(),
        format: MediaFormat::Tgs,
        cache,
        custom_emoji_id: None,
        width: 512,
        height: 512,
        thumbnail_file_id: 0,
        thumb: MediaCache::Missing,
        is_favorite: false,
        premium: false,
    }
}

fn media_gif(file_id: i32, cache: MediaCache) -> GifContract {
    GifContract {
        file_id,
        thumbnail_file_id: 0,
        width: 320,
        height: 180,
        duration: 2,
        cache,
        is_saved: false,
    }
}

fn media_options<'a>(
    media: &'a MediaPaneState,
    renderer: &'a dyn MediaTileRenderer,
) -> PickerOptions<'a> {
    PickerOptions {
        panel_size: Some(Vec2::new(360.0, 420.0)),
        media: Some(media),
        media_renderer: Some(renderer),
        ..Default::default()
    }
}

#[test]
fn composer_media_tabs_are_emoji_sticker_gif_in_order() {
    // StickerPanel 的底部 tab 顺序：Emoji -> GIF -> 贴纸。
    assert_eq!(
        media_pane_tabs(),
        [None, Some(MediaPane::Gif), Some(MediaPane::Sticker)]
    );
    assert_eq!(
        pane_tab_content(None).1,
        crate::i18n::tr("lng_switch_emoji", "Emoji")
    );
    assert_eq!(
        pane_tab_content(Some(MediaPane::Gif)).1,
        crate::i18n::tr("lng_switch_gifs", "GIF 动态图")
    );
    assert_eq!(
        pane_tab_content(Some(MediaPane::Sticker)).1,
        crate::i18n::tr("lng_switch_stickers", "表情")
    );
}

#[test]
fn sticker_pane_paints_only_ready_tiles() {
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let renderer = CountingRenderer {
        stickers: std::cell::Cell::new(0),
        gifs: std::cell::Cell::new(0),
    };
    // 贴纸 pane 现在按分组画（收藏 / 最近 / 已安装 …），一个分组内仍然
    // 只把 Ready 的格子交给渲染器：Downloading / Failed 必须留给占位。
    let media = MediaPaneState {
        pane: Some(MediaPane::Sticker),
        sticker_groups: vec![media_contract::StickerGroupContract {
            key: "set:1".into(),
            title: "Demo".into(),
            set_id: 1,
            kind: media_contract::StickerGroupKind::Installed,
            stickers: vec![
                media_sticker(1, MediaCache::Ready("/tmp/1.tgs".into())),
                media_sticker(2, MediaCache::Downloading),
                media_sticker(3, MediaCache::Failed),
                media_sticker(4, MediaCache::Ready("/tmp/4.tgs".into())),
            ],
            size: 4,
            lazy: false,
        }],
        active_group: Some("set:1".into()),
        ..Default::default()
    };
    let options = media_options(&media, &renderer);
    let mut state = PickerState::new(Host::Composer);
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        show(ui, &mut state, &options);
    });
    output.textures_delta.clear();
    assert_eq!(renderer.stickers.get(), 2, "只有 Ready 的格子能交给渲染器");
    assert_eq!(renderer.gifs.get(), 0);
    assert!(state.media_actions.is_empty());
}

#[test]
fn gif_pane_paints_thumbnail_only() {
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let renderer = CountingRenderer {
        stickers: std::cell::Cell::new(0),
        gifs: std::cell::Cell::new(0),
    };
    let media = MediaPaneState {
        pane: Some(MediaPane::Gif),
        gifs: vec![
            media_gif(1, MediaCache::Ready("/tmp/1.jpg".into())),
            media_gif(2, MediaCache::Downloading),
        ],
        gif_has_more: false,
        ..Default::default()
    };
    let options = media_options(&media, &renderer);
    let mut state = PickerState::new(Host::Composer);
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        show(ui, &mut state, &options);
    });
    output.textures_delta.clear();
    assert_eq!(renderer.gifs.get(), 1, "GIF 格只渲染缩略图已就绪的项");
    assert_eq!(renderer.stickers.get(), 0);
    assert!(!state
        .media_actions
        .iter()
        .any(|action| matches!(action, MediaAction::LoadMore)));
}

#[test]
fn other_hosts_never_render_media_panes() {
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let renderer = CountingRenderer {
        stickers: std::cell::Cell::new(0),
        gifs: std::cell::Cell::new(0),
    };
    let media = MediaPaneState {
        pane: Some(MediaPane::Sticker),
        stickers: vec![media_sticker(1, MediaCache::Ready("/tmp/1.tgs".into()))],
        ..Default::default()
    };
    let options = media_options(&media, &renderer);
    for host in [Host::Status, Host::Reaction { message_id: 1 }, Host::Folder] {
        let mut state = PickerState::new(host);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            show(ui, &mut state, &options);
        });
        output.textures_delta.clear();
    }
    assert_eq!(renderer.stickers.get(), 0, "非 Composer host 不画贴纸格");
}

#[test]
fn sticker_pane_reports_only_visible_tiles_and_groups() {
    // 也不进可见集合——宿主据此只给可见格子排下载、只给可见懒加载分组补拉贴纸集。
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let renderer = CountingRenderer {
        stickers: std::cell::Cell::new(0),
        gifs: std::cell::Cell::new(0),
    };
    // 40 个分组，每组 32 张：内容高度远超 420pt 的面板。
    let groups: Vec<media_contract::StickerGroupContract> = (0..40)
        .map(|set| media_contract::StickerGroupContract {
            key: format!("set:{set}"),
            title: format!("Set {set}"),
            set_id: set,
            kind: media_contract::StickerGroupKind::Installed,
            stickers: (0..32)
                .map(|index| {
                    let id = set as i32 * 100 + index;
                    let mut sticker = media_sticker(id, MediaCache::Ready("/tmp/x.tgs".into()));
                    sticker.thumbnail_file_id = id + 100_000;
                    sticker.thumb = MediaCache::Missing;
                    sticker
                })
                .collect(),
            size: 32,
            lazy: false,
        })
        .collect();
    let media = MediaPaneState {
        pane: Some(MediaPane::Sticker),
        sticker_groups: groups,
        active_group: Some("set:0".into()),
        ..Default::default()
    };
    let options = media_options(&media, &renderer);
    let mut state = PickerState::new(Host::Composer);
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        show(ui, &mut state, &options);
    });
    output.textures_delta.clear();
    let (visible_groups, visible_thumbs, visible_mains) = state.media_visible();
    assert!(!visible_groups.is_empty(), "首屏至少要有一个分组进可视区");
    assert!(visible_groups.len() < 40, "离屏分组不能算进可见集合");
    assert!(
        visible_mains.len() < 32 * 40,
        "只有可视区的格子才该被排下载"
    );
    assert_eq!(
        visible_thumbs.len(),
        visible_mains.len(),
        "缩略图与本体一一对应"
    );
    assert!(renderer.stickers.get() < 32 * 40, "离屏格子不该交给渲染器");
}

#[test]
fn sticker_grid_packs_five_taller_columns() {
    let tile = super::media_sticker::grid_tile(360.0);
    let inner = 360.0 - PANEL_PADDING * 2.0;
    assert!((tile.x - (inner - 4.0 * 4.0) / 5.0).abs() < 0.01);
    assert!(tile.y > tile.x, "格子要比正方形更高");
    assert_eq!(super::media_sticker::rows_for(11), 3);
    let three_rows = super::media_sticker::grid_height(tile, 11);
    assert!((three_rows - (tile.y * 3.0 + 8.0)).abs() < 0.01);
}

#[test]
fn navigation_scroll_eases_instead_of_jumping() {
    let now = Instant::now();
    let anim = ScrollAnim::new(0.0, 120.0, now);
    let total = anim.duration();
    let (early, active) = anim.offset(now + total / 4);
    assert!(active, "前四分之一仍在动画中");
    assert!(
        early < 30.0,
        "前四分之一才刚起步，应该明显慢于匀速（got {early}）"
    );
    let (mid, active) = anim.offset(now + total / 2);
    assert!(active, "半程仍在动画中");
    assert!((mid - 60.0).abs() < 0.01, "缓入缓出的中点正好走一半");
    let (late, _) = anim.offset(now + total.mul_f32(0.9));
    assert!(late > 100.0, "最后一段必须减速收尾，不是匀速滑到底");
    let (end, active) = anim.offset(now + total);
    assert!(!active);
    assert_eq!(end, 120.0);
}

#[test]
fn scrolling_sticker_pane_defers_render_and_downloads() {
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let renderer = CountingRenderer {
        stickers: std::cell::Cell::new(0),
        gifs: std::cell::Cell::new(0),
    };
    let media = MediaPaneState {
        pane: Some(MediaPane::Sticker),
        sticker_groups: vec![media_contract::StickerGroupContract {
            key: "set:1".into(),
            title: "Demo".into(),
            set_id: 1,
            kind: media_contract::StickerGroupKind::Installed,
            stickers: (1..=12)
                .map(|id| media_sticker(id, MediaCache::Ready("/tmp/x.tgs".into())))
                .collect(),
            size: 12,
            lazy: false,
        }],
        active_group: Some("set:1".into()),
        ..Default::default()
    };
    let options = media_options(&media, &renderer);
    let mut state = PickerState::new(Host::Composer);
    state.media_scroll_settle_at = Some(Instant::now() + Duration::from_millis(500));
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        show(ui, &mut state, &options);
    });
    output.textures_delta.clear();
    assert_eq!(
        renderer.stickers.get(),
        0,
        "滚动途中不渲染贴纸 / 不播放动画"
    );
    let (_, thumbs, mains) = state.media_visible();
    assert!(
        thumbs.is_empty() && mains.is_empty(),
        "滚动途中不登记可见格子"
    );
}

struct FrozenCountingRenderer {
    live: std::cell::Cell<usize>,
    frozen: std::cell::Cell<usize>,
}

impl MediaTileRenderer for FrozenCountingRenderer {
    fn paint_sticker(&self, _ui: &Ui, _sticker: &StickerContract, _rect: Rect) -> bool {
        self.live.set(self.live.get() + 1);
        true
    }

    fn paint_gif(&self, _ui: &Ui, _gif: &GifContract, _rect: Rect) -> bool {
        self.live.set(self.live.get() + 1);
        true
    }

    fn paint_sticker_cached(&self, _ui: &Ui, sticker: &StickerContract, _rect: Rect) -> bool {
        let ready = matches!(sticker.cache, MediaCache::Ready(_))
            || matches!(sticker.thumb, MediaCache::Ready(_));
        if ready {
            self.frozen.set(self.frozen.get() + 1);
        }
        ready
    }
}

#[test]
fn scrolling_keeps_loaded_stickers_visible_without_reloading() {
    // 不能被打回骨架（「每次滚动都重新加载」）；未加载的才保持骨架。
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let renderer = FrozenCountingRenderer {
        live: std::cell::Cell::new(0),
        frozen: std::cell::Cell::new(0),
    };
    let media = MediaPaneState {
        pane: Some(MediaPane::Sticker),
        sticker_groups: vec![media_contract::StickerGroupContract {
            key: "set:1".into(),
            title: "Demo".into(),
            set_id: 1,
            kind: media_contract::StickerGroupKind::Installed,
            stickers: vec![
                media_sticker(1, MediaCache::Ready("/tmp/1.tgs".into())),
                media_sticker(2, MediaCache::Ready("/tmp/2.tgs".into())),
                media_sticker(3, MediaCache::Missing),
                media_sticker(4, MediaCache::Missing),
            ],
            size: 4,
            lazy: false,
        }],
        active_group: Some("set:1".into()),
        ..Default::default()
    };
    let options = media_options(&media, &renderer);
    let mut state = PickerState::new(Host::Composer);
    state.media_scroll_settle_at = Some(Instant::now() + Duration::from_millis(500));
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        show(ui, &mut state, &options);
    });
    output.textures_delta.clear();
    assert_eq!(
        renderer.live.get(),
        0,
        "滚动途中不走 live 渲染（不推进动画）"
    );
    assert!(
        renderer.frozen.get() >= 2,
        "已加载的贴纸必须继续用缓存纹理显示"
    );
}

#[test]
fn set_pill_navigation_skips_premium_gate() {
    // 会员判定只在真正使用自定义 emoji 时发生。
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let renderer = CountingRenderer {
        stickers: std::cell::Cell::new(0),
        gifs: std::cell::Cell::new(0),
    };
    let media = MediaPaneState {
        pane: None,
        custom_emoji_sets: vec![media_contract::StickerSetContract {
            id: 7,
            title: "Demo Set".into(),
            emoji: "😀".into(),
            installed: true,
            cover: None,
            premium: false,
        }],
        premium_user: false,
        ..Default::default()
    };
    let options = media_options(&media, &renderer);
    let mut state = PickerState::new(Host::Composer);
    state.set_custom_groups(vec![CustomEmojiGroup {
        title: "Demo Set".into(),
        emoji: vec![CustomEmoji::new(1, "😀")],
    }]);
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        show(ui, &mut state, &options);
    });
    output.textures_delta.clear();
    let panel = state.last_panel_rect.expect("首帧应记录面板矩形");
    // 搜索区 48 + 工具栏行内 4，胶囊行 32 高：首个合集胶囊在 x=84。
    let pos = Pos2::new(panel.left() + 100.0, panel.top() + 70.0);
    let mut input = egui::RawInput::default();
    input.events.push(egui::Event::PointerMoved(pos));
    input.events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::default(),
    });
    input.events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::default(),
    });
    let mut output = ctx.run_ui(input, |ui| {
        show(ui, &mut state, &options);
    });
    output.textures_delta.clear();
    assert!(
        !state
            .media_actions
            .iter()
            .any(|action| matches!(action, MediaAction::PremiumRequired)),
        "导航点击不该要求会员"
    );
    assert!(
        state.scroll_anim.is_some() || state.pending_scroll.is_some(),
        "点击合集胶囊应触发滚动定位"
    );
}

#[test]
fn mobile_sheet_height_scales_and_respects_keyboard() {
    let free = mobile_sheet_height(780.0, 0.0);
    assert!(free > 300.0 && free <= 460.0);
    let with_ime = mobile_sheet_height(780.0, 320.0);
    assert!(with_ime < free, "键盘弹起时抽屉高度收敛");
    assert!(with_ime >= 180.0, "至少留出可用区域");
}

#[test]
fn mobile_overlay_is_a_bottom_sheet_spanning_viewport_width() {
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let media = MediaPaneState::default();
    let options = PickerOptions {
        mobile: true,
        media: Some(&media),
        ..Default::default()
    };
    let mut state = PickerState::new(Host::Composer);
    let screen = rect(0.0, 0.0, 390.0, 780.0);
    let mut input = egui::RawInput::default();
    input.screen_rect = Some(screen);
    let mut output = ctx.run_ui(input, |ui| {
        let _ = show_overlay(ui.ctx(), &mut state, &options);
    });
    output.textures_delta.clear();
    let panel = state.last_panel_rect.expect("首帧应记录面板矩形");
    assert!((panel.left() - screen.left()).abs() < 0.01, "抽屉贴左缘");
    assert!((panel.right() - screen.right()).abs() < 0.01, "抽屉铺满屏宽");
    assert!(
        (panel.bottom() - screen.bottom()).abs() < 0.5,
        "抽屉贴屏幕底边 panel={panel:?} screen={screen:?}"
    );
    let expected = mobile_sheet_height(screen.height(), 0.0);
    assert!(
        (panel.height() - expected).abs() < 0.5,
        "高度按屏幕比例算 panel={panel:?} expected={expected}"
    );
}

#[test]
fn clicking_the_anchor_is_not_an_outside_click() {
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let anchor = rect(300.0, 100.0, 24.0, 24.0);
    let mut state = PickerState::new(Host::Status).with_anchor(anchor);
    let options = PickerOptions::default();
    let screen = rect(0.0, 0.0, 800.0, 600.0);
    // 首帧让面板注册 last_panel_rect。
    let mut input = egui::RawInput::default();
    input.screen_rect = Some(screen);
    let mut output = ctx.run_ui(input, |ui| {
        let _ = show_overlay(ui.ctx(), &mut state, &options);
    });
    output.textures_delta.clear();
    let pos = anchor.center();
    let mut input = egui::RawInput::default();
    input.screen_rect = Some(screen);
    input.events.push(egui::Event::PointerMoved(pos));
    input.events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    let mut actions = Vec::new();
    let mut output = ctx.run_ui(input, |ui| {
        actions = show_overlay(ui.ctx(), &mut state, &options);
    });
    output.textures_delta.clear();
    assert!(!actions.contains(&Action::Close), "点触发按钮不算点空白");
}
