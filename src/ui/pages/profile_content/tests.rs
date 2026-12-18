//! 资料页标签内容的单测：宫格度量、格式化契约、各 tab 空态 / 错误 / 加载行高度。

use eframe::egui::{self, Pos2, Rect, Vec2};

use crate::store::profile::{MediaKind, MediaTile, ProfileData, ProfileTabKey};
use crate::ui::pages::profile::{ProfileOutcome, ProfileUiState};

use super::common::{
    cell_rect, first_letter, fmt_duration, fmt_file_size, grid_metrics_for_width, tab_has_more,
    tab_is_empty,
};
use super::tab_content_with_state;

fn test_profile() -> ProfileData {
    let mut data = crate::store::profile::for_contact(&crate::store::models::ContactItem {
        id: 42,
        deleted: false,
        name: "测试用户".to_owned(),
        username: Some("tester".to_owned()),
        accent: 3,
        online: true,
        is_mutual_contact: false,
        status: "在线".to_owned(),
        photo: None,
    });
    data.tabs = [
        ProfileTabKey::Stories,
        ProfileTabKey::Archived,
        ProfileTabKey::Gifts,
        ProfileTabKey::Groups,
        ProfileTabKey::Members,
        ProfileTabKey::Media,
        ProfileTabKey::Files,
        ProfileTabKey::Links,
        ProfileTabKey::Music,
        ProfileTabKey::Voice,
        ProfileTabKey::Gifs,
    ]
    .into_iter()
    .map(|key| crate::store::profile::ProfileTab { key, count: 1 })
    .collect();
    data
}

#[test]
fn grid_metrics_fill_width_without_negative_cells() {
    let (width, cell) = grid_metrics_for_width(320.0, 5, 4.0);
    assert_eq!(width, 320.0);
    assert!((cell * 5.0 + 16.0 - width).abs() < 0.001);
    assert!(grid_metrics_for_width(1.0, 5, 4.0).1 >= 1.0);
    let row = Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(320.0, 60.0));
    let cell_rect = cell_rect(row, 2, 60.0, 60.0, 4.0);
    assert_eq!(cell_rect.min, Pos2::new(138.0, 20.0));
}

#[test]
fn formatting_contracts_are_stable() {
    assert_eq!(fmt_duration(0), "0:00");
    assert_eq!(fmt_duration(65), "1:05");
    assert_eq!(fmt_file_size(1024), "1.0 KB");
    assert_eq!(first_letter("", "https://example.com"), "H");
    assert_eq!(first_letter("telegram", ""), "T");
}

#[test]
fn tab_empty_and_more_state_cover_all_tabs() {
    let mut data = test_profile();
    data.stories.clear();
    data.archived_stories.clear();
    data.gifts.clear();
    data.common_groups.clear();
    data.members.clear();
    data.media.clear();
    data.files.clear();
    data.links.clear();
    data.music.clear();
    data.voice.clear();
    for tab in data.tabs.iter().map(|tab| tab.key) {
        if tab == ProfileTabKey::Gifts {
            // 礼物加载态 / 空态由 ui::components::gift::grid 自己画，tab 内容不提前判空。
            assert!(!tab_is_empty(&data, tab));
            continue;
        }
        assert!(tab_is_empty(&data, tab), "{tab:?}");
    }
    data.media.push(MediaTile {
        kind: MediaKind::Photo,
        photo: None,
        gradient: 1,
        duration: 0,
        chat_id: None,
        message_id: None,
    });
    assert!(!tab_is_empty(&data, ProfileTabKey::Media));
    assert!(tab_is_empty(&data, ProfileTabKey::Gifs));
    data.media.push(MediaTile {
        kind: MediaKind::Gif,
        photo: None,
        gradient: 2,
        duration: 1,
        chat_id: None,
        message_id: None,
    });
    assert!(!tab_is_empty(&data, ProfileTabKey::Gifs));
    data.media_cursor.insert(ProfileTabKey::Media, 99);
    assert!(tab_has_more(&data, ProfileTabKey::Media));
    data.media_cursor.clear();
    data.tabs
        .iter_mut()
        .find(|tab| tab.key == ProfileTabKey::Files)
        .unwrap()
        .count = 2;
    assert!(
        !tab_has_more(&data, ProfileTabKey::Files),
        "只有标签角标（total_count）不能当作还有下一页"
    );
    data.media_cursor.insert(ProfileTabKey::Files, 42);
    assert!(tab_has_more(&data, ProfileTabKey::Files));
}

#[test]
fn empty_error_and_loading_tabs_layout_headlessly() {
    let mut data = test_profile();
    data.stories.clear();
    data.archived_stories.clear();
    data.gifts.clear();
    data.common_groups.clear();
    data.members.clear();
    data.media.clear();
    data.files.clear();
    data.links.clear();
    data.music.clear();
    data.voice.clear();
    let ctx = egui::Context::default();
    let mut state = ProfileUiState::default();
    state.set_tab_error(ProfileTabKey::Files, Some("加载失败".to_owned()));
    state.set_tab_loading_more(ProfileTabKey::Media, true);
    let mut heights = Vec::new();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(420.0, 640.0))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for tab in data.tabs.iter().map(|tab| tab.key) {
                    let top = ui.cursor().min.y;
                    let mut out = ProfileOutcome::default();
                    tab_content_with_state(ui, &data, tab, &mut state, &mut out);
                    heights.push(ui.cursor().min.y - top);
                    assert!(out.actions.is_empty());
                }
            });
        },
    );
    output.textures_delta.clear();
    assert!(heights.iter().all(|height| *height > 0.0), "{heights:?}");
}

#[test]
fn shared_media_empty_tabs_render_blank_like_web() {
    let mut data = test_profile();
    data.media.clear();
    data.files.clear();
    data.links.clear();
    data.music.clear();
    data.voice.clear();
    let ctx = egui::Context::default();
    let mut state = ProfileUiState::default();
    let tabs = [
        ProfileTabKey::Media,
        ProfileTabKey::Gifs,
        ProfileTabKey::Files,
        ProfileTabKey::Links,
        ProfileTabKey::Music,
        ProfileTabKey::Voice,
    ];
    let mut heights = Vec::new();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(420.0, 640.0))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for tab in tabs {
                    let top = ui.cursor().min.y;
                    let mut out = ProfileOutcome::default();
                    tab_content_with_state(ui, &data, tab, &mut state, &mut out);
                    heights.push(ui.cursor().min.y - top);
                    assert!(out.actions.is_empty());
                }
            });
        },
    );
    output.textures_delta.clear();
    // 共享媒体空态是空白区块（py-4 → 上下各 16，共 32）。
    assert!(
        heights
            .iter()
            .all(|height| *height > 0.0 && *height <= 40.0),
        "{heights:?}"
    );
}
