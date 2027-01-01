//! 资料页标签内容区（动态 / 归档动态 / 礼物 / 成员 / 共同群组 / 共享媒体 / 文件 / 链接 / 音乐 / 语音 / GIF）。
//!
//! 第六部分「各 Tab 内容区」（第 722–1120 行）
//! 规格来自 docs/spec-profile-page.md §6。尺寸按 px→pt 1:1 换算
//! （Tailwind：gap-1 = 4、gap-1.5 = 6、rounded-lg = 8、rounded-xl = 12、py-2.5 = 10、
//! py-4 = 16、py-6 = 24、px-3 = 12、w-10/h-10 = 40）。
//!
//! 内容区本身已经处在页面滚动区里（外层 Frame 已有左右 16 / 上 12 内边距），
//! 所以这里只用 ui.available_width() 算列宽/行宽；每一行、每一格都通过
//! ui.allocate_exact_size 真实占位，否则滚动区高度会算错（宫格尤其明显）。
//!
//! 空态：共享媒体/文件/链接/音乐/语音/GIF tab 只有 count>0 才会出现
//! 因此无数据时渲染空白（spec §6.12）；只有「成员」有无数据文案。
//! 这里只做静态展示：不绑定点击、不弹 toast。
//!
//! 模块按职责拆分，对外路径为 `crate::ui::pages::profile_content`：
//! common 配色 / 文字 / 度量 / 空态与加载错误行，stories 动态与归档动态宫格，
//! media 共享媒体与 GIF 宫格，people 成员与共同群组列表，
//! lists 文件 / 链接 / 音乐 / 语音行列表。

mod common;
mod lists;
mod media;
mod people;
mod stories;

/// 切换账号时清理动态封面贴图缓存（story_id 按账号唯一）。
pub(crate) fn reset_story_covers() {
    stories::reset_covers();
}

use eframe::egui::{Sense, Ui, Vec2};

use crate::store::profile::{MediaKind, MediaTile, ProfileData, ProfileTabKey};
use crate::ui::components::settings_kit;
use crate::ui::pages::profile::{ProfileOutcome, ProfileUiAction, ProfileUiState};

use common::{
    is_shared_media_tab, loading_more_row, tab_error, tab_has_more, tab_icon, tab_is_empty,
};
use lists::{file_list, link_list, music_list, voice_list};
use media::media_grid;
use people::{group_list, member_list};
use stories::story_grid;

pub fn tab_content(ui: &mut Ui, data: &ProfileData, tab: ProfileTabKey) {
    let mut state = ProfileUiState::default();
    let mut out = ProfileOutcome::default();
    tab_content_with_state(ui, data, tab, &mut state, &mut out);
}

pub fn tab_content_with_state(
    ui: &mut Ui,
    data: &ProfileData,
    tab: ProfileTabKey,
    state: &mut ProfileUiState,
    out: &mut ProfileOutcome,
) {
    if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
        eprintln!("[profile-debug] tab_content {:?}", tab);
    }
    ui.spacing_mut().item_spacing.y = 0.0;
    let error = state.tab_state(tab).error.clone();
    if let Some(error) = error {
        tab_error(ui, tab, &error, state, out);
        if tab_is_empty(data, tab) {
            if tab == ProfileTabKey::Members && data.member_loading {
                loading_more_row(ui);
            }
            return;
        }
    }
    if tab_is_empty(data, tab) {
        // 共同群组首页在飞时也画加载行（回包 / 失败 / 超时都会收敛）。
        let groups_loading = tab == ProfileTabKey::Groups && data.common_groups_loading;
        // 计数在飞（标签栏还没出现）或这一页正在请求：画加载行。
        // 失败后 media_cursor 会被写成 0（已请求过），改由上面的错误行处理。
        let members_loading = tab == ProfileTabKey::Members && data.member_loading;
        if groups_loading
            || data.media_pending.contains_key(&tab)
            || members_loading
            || (data.counts_waiting > 0
                && !data.media_cursor.contains_key(&tab)
                && is_shared_media_tab(tab))
        {
            loading_more_row(ui);
        } else if is_shared_media_tab(tab) {
            // 这六个共享媒体标签只在 count>0 时出现，无数据时区块空白（spec §6.12）；
            // 保留 py-4 的上下各 16，避免内容高度塌缩。
            ui.add_space(32.0);
        } else {
            settings_kit::empty_hint(ui, tab_icon(tab), &format!("暂无{}", tab.label()));
        }
        return;
    }
    match tab {
        ProfileTabKey::Stories => story_grid(ui, &data.stories, tab, out),
        ProfileTabKey::Archived => story_grid(ui, &data.archived_stories, tab, out),
        ProfileTabKey::Gifts => crate::ui::components::gift::grid(ui, data, state, out),
        ProfileTabKey::Groups => group_list(ui, &data.common_groups, tab, out),
        ProfileTabKey::Members => member_list(ui, &data.members, tab, out),
        ProfileTabKey::Media => media_grid(ui, state, &data.media, tab, out),
        ProfileTabKey::Gifs => {
            let gifs: Vec<MediaTile> = data
                .media
                .iter()
                .filter(|m| m.kind == MediaKind::Gif)
                .cloned()
                .collect();
            media_grid(ui, state, &gifs, tab, out);
        }
        ProfileTabKey::Files => file_list(ui, state, &data.files, tab, out),
        ProfileTabKey::Links => link_list(ui, state, &data.links, tab, out),
        ProfileTabKey::Music => music_list(ui, state, &data.music, tab, out),
        ProfileTabKey::Voice => voice_list(ui, state, &data.voice, tab, out),
    }
    // 共同群组首页在飞：列表底部同样画加载行（getChat 补齐标题时也会进这个分支）。
    // 加载行只看「这一页是否在飞」（store 的 media_pending），不再依赖 UI 自己
    // 置的 loading_more：请求没发出去 / 被队列拒绝时那个标记会永远停在 true。
    if tab == ProfileTabKey::Groups && data.common_groups_loading {
        loading_more_row(ui);
    } else if tab == ProfileTabKey::Members && data.member_loading {
        loading_more_row(ui);
    } else if data.media_pending.contains_key(&tab) {
        loading_more_row(ui);
    } else if tab_has_more(data, tab)
        || (tab == ProfileTabKey::Members
            && data.member_loaded
            && !data.member_exhausted
            && data.member_next_offset > 0)
    {
        // 使用可见哨兵自动续页；保留 28pt 占位，避免内容底部高度塌缩。
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::hover());
        if ui.is_rect_visible(rect) {
            state.set_tab_error(tab, None);
            out.push(ProfileUiAction::LoadMore(tab));
        }
    }
}
