//! 资料页整页骨架：滚动、hero、卡片区、标签栏与弹层编排。

use super::bot_add::BotTargetChat;
use super::cards::{
    community_entry_card, counts_loading_row, personal_channel_card, saved_cards, wallet_overlay,
};
use super::dialogs::{profile_dialog_ui, secret_chat_card};
use super::hero::hero;
use super::info_card::info_card;
use super::menu::{info_row_menu, profile_more_menu, shared_context_menu};
use super::state::{ProfileOutcome, ProfileUiState};
use super::top_bar::{
    count_label, dock_name_top, name_top_at_rest, profile_top_bar, profile_top_fade, tab_highlight,
    tab_icon, tab_key, TopBarArgs,
};
use super::{PROFILE_BAR_H, TAB_BAR_PAD_Y, TOP_INSET};
use crate::settings::Settings;
use crate::store::profile::{ProfileData, ProfileDialog, ProfileKind};
use crate::ui::components::folder_bar;
use crate::ui::pages::profile_content;
use eframe::egui::{self, Pos2, Rect, Sense, Ui, Vec2};

/// 资料页整页（自带纵向滚动）。
///
/// tab 由调用方保存（切页/关闭后重置），越界时自动回到第一个标签。
pub fn profile_page(
    ui: &mut Ui,
    data: &ProfileData,
    tab: &mut usize,
    settings: &Settings,
) -> ProfileOutcome {
    // 兼容旧 App 调用：状态按资料 id 存在 egui 临时数据里，新 App 应改用
    // `profile_page_with_state` 自己持有状态，以便处理异步动作回包。
    let state_id = egui::Id::unique(("profile_ui_state", data.id));
    let mut state = ui
        .data(|d| d.get_temp::<ProfileUiState>(state_id))
        .unwrap_or_default();
    let out = profile_page_with_state(ui, data, tab, settings, &mut state, &[]);
    ui.data_mut(|d| d.insert_temp(state_id, state));
    out
}

/// 完整资料页入口：调用方持有 `state`，并将 `out.actions` 接到业务层。
pub fn profile_page_with_state(
    ui: &mut Ui,
    data: &ProfileData,
    tab: &mut usize,
    settings: &Settings,
    state: &mut ProfileUiState,
    bot_targets: &[BotTargetChat],
) -> ProfileOutcome {
    if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
        eprintln!(
            "[profile-debug] page id={} kind={:?} tabs={}",
            data.id,
            data.kind,
            data.tabs.len()
        );
    }
    state.sync_profile(data);
    // 截图验收钩子：TD_PROFILE_DIALOG=protected_content|auto_delete|secret_key|emoji_status
    // 打开资料页时直接展开对应弹层（与 TD_PROFILE_MORE 同性质，只影响当前进程）。
    // 同一个资料只应用一次：用户关掉后不会被 env 反复重新打开。
    if state.dialog == ProfileDialog::None {
        let seen_id = egui::Id::unique(("profile_debug_dialog_seen", data.id));
        if !ui.data(|d| d.get_temp::<bool>(seen_id)).unwrap_or(false) {
            ui.data_mut(|d| d.insert_temp(seen_id, true));
            if let Ok(value) = std::env::var("TD_PROFILE_DIALOG") {
                state.dialog = ProfileDialog::from_debug_env(&value);
            }
        }
    }
    // 截图验收钩子：TD_PROFILE_MORE=1 打开资料页时直接展开「更多」菜单
    // （TD_PROFILE_MORE=json 同时强制显示开发者「复制原始 JSON」子项，不必改设置文件）。
    // 只影响当前进程，不写入设置，和其他 TD_* 调试钩子同性质。
    if !state.more_open {
        if let Ok(value) = std::env::var("TD_PROFILE_MORE") {
            if !value.is_empty() && value != "0" {
                state.more_open = true;
                state.more_just_opened = true;
                let viewport = ui.ctx().viewport_rect();
                state.more_anchor =
                    Some(Pos2::new(viewport.width() * 0.55, viewport.height() * 0.28));
            }
        }
    }
    // 截图验收钩子：TD_PROFILE_WALLET=1 打开资料页时直接展开钱包大卡浮层（同 TD_PROFILE_MORE，
    // 只影响当前进程，不写设置）。每份资料只触发一次——否则用户关掉浮层后下一帧又会被重新打开，
    // 关闭态（Esc / 点遮罩 / 关闭钮）就没法验。
    if !state.wallet_open && data.wallet.is_some() {
        let demo_id = egui::Id::unique(("profile_wallet_demo", data.id));
        if !ui.data(|d| d.get_temp::<bool>(demo_id)).unwrap_or(false) {
            if let Ok(value) = std::env::var("TD_PROFILE_WALLET") {
                if !value.is_empty() && value != "0" {
                    ui.data_mut(|d| d.insert_temp(demo_id, true));
                    state.wallet_open = true;
                    state.wallet_just_opened = true;
                    state.wallet_tilt = crate::ui::components::wallet_card::TiltState::default();
                }
            }
        }
    }
    let mut out = ProfileOutcome::default();
    if *tab >= data.tabs.len() {
        *tab = 0;
    }

    // 标签栏吸顶：滚动到标签栏越过页顶后，在上方重画一条。
    // 内联条与吸顶条都走 folder_bar::chat_bar（与对话列表分组栏同一份实现），
    // 内联条被滚动区裁掉的部分不会响应点击，两条只差 id 前缀（profile / profile_sticky）。
    // Android 竖屏无顶部栏：状态栏高度先留出来（内容 / 返回钮落到状态栏下沿），
    // 页面背景 / 壁纸仍从屏幕顶边铺起；滚动内容可穿到状态栏后面。
    let top_safe = crate::ui::top_safe_inset(ui.ctx());
    // 顶部留出一点边距：内容和返回钮不贴死页顶。内容区整体下移，遮罩从真实的页顶开始。
    let page = ui.available_rect_before_wrap();
    let view = Rect::from_min_max(
        Pos2::new(page.left(), page.top() + top_safe + TOP_INSET),
        page.max,
    );
    // 内容坐标里的「页面矩形」：整体下移状态栏高度，供 hero 静止位置等几何换算使用。
    let content_page =
        Rect::from_min_size(Pos2::new(page.left(), page.top() + top_safe), page.size());
    // 吸顶条接管时不再画内联条（两者同时绘制会出现重复分类栏）。
    let mut inline_pinned = false;
    let mut clicked: Option<usize> = None;

    // 标签文案取语言包的同一批 key
    // 每帧按当前语言包重取，切语言后即时生效（不能缓存成 const/静态字符串）。
    let tab_labels: Vec<String> = data
        .tabs
        .iter()
        .map(|t| crate::i18n::tr(tab_key(t.key), t.key.label()))
        .collect();
    let tabs: Vec<folder_bar::Tab> = data
        .tabs
        .iter()
        .enumerate()
        .map(|(i, t)| folder_bar::Tab {
            label: &tab_labels[i],
            icon: tab_icon(t.key),
            badge: (t.count > 0).then(|| count_label(t.count)),
        })
        .collect();
    let highlight = tab_highlight(ui, data.id, *tab);
    // 内容区最小高度：min-h-[70vh] 是「保证能滚到标签栏吸顶」的兜底；这里按实际
    // 视口算——不够吸顶就补到刚好能吸顶（胶囊统一 36 + py-2 8 + 上下 12/96 边距），
    // 否则切到短标签后滚动位置会被夹到最大值，标签栏停在页面中间（用 scrollTop 回正）。
    let content_min = (view.height() - 148.0).max(view.height() * 0.7).max(0.0);

    // 触控纵向滚动统一走手势仲裁：手指先落在正文 / 标签栏等子控件上时也由本页接管，
    // 不会因为子控件抢走拖拽而停在原地。
    let scroll_salt = ("profile_page_scroll", data.id);
    let mut scroll =
        crate::ui::components::touch_scroll::vertical(scroll_salt).auto_shrink([false, false]);
    // 调试：TD_PROFILE_SCROLL=<pt> 预置滚动位置（截图验收 tab 内容区用，同 TD_LIST_SCROLL）
    if let Ok(v) = std::env::var("TD_PROFILE_SCROLL") {
        if let Ok(f) = v.trim().parse::<f32>() {
            scroll = scroll.vertical_scroll_offset(f);
        }
    }
    crate::ui::components::touch_scroll::prepare(ui, scroll_salt);
    let scroll_out = scroll.show(ui, |ui| {
        if top_safe > 0.0 {
            // 首屏 hero / 卡片从状态栏下沿开始；向上滚动时内容可穿到状态栏后面（裁剪仍是整页）。
            ui.add_space(top_safe);
        }
        hero(ui, data, state, &mut out);

        // 用户模式专属：资料音乐 / Gram 钱包同一排，然后个人频道订阅卡。
        if data.is_user_mode() && (data.saved_music.is_some() || data.wallet.is_some()) {
            saved_cards(ui, data, state, &mut out);
        }
        if data.is_user_mode() {
            personal_channel_card(ui, data, &mut out);
        }

        // 个人信息卡与秘密聊天专属卡片。
        info_card(ui, data, state, &mut out);
        if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
            eprintln!("[profile-debug] info_card returned");
        }
        if data.kind == ProfileKind::Secret {
            secret_chat_card(ui, data, state, &mut out);
        }
        // 社区入口卡片：放在资料内容末尾、标签栏之前。
        community_entry_card(ui, data);

        // 第四部分 + 第五部分：标签栏 + 内容
        if data.has_tabs() {
            ui.add_space(20.0); // mt-5
                                // 资料页标签栏：容器 `px-4 py-2`（左右 16 / 上下 8），胶囊宽度 = 内容宽 - 32
                                // 外框高度所有样式统一由 folder_bar::bar_height 给出（36）。
                                // 资料页与对话列表走同一份 folder_bar::chat_bar，只是这里多一层 16/8 的内缩。
            let bar_h = folder_bar::bar_height(settings.folder_style);
            let (host, _) = ui.allocate_exact_size(
                Vec2::new(ui.available_width(), bar_h + TAB_BAR_PAD_Y * 2.0),
                Sense::hover(),
            );
            let bar_area = Rect::from_min_size(
                Pos2::new(host.left() + 16.0, host.top() + TAB_BAR_PAD_Y),
                Vec2::new((host.width() - 32.0).max(1.0), bar_h),
            );
            // 吸顶条的停靠位置是固定的：胶囊上沿 = 页顶留白 + 顶部栏高 + 分类栏容器 py-2。
            // 内联条滚到这里（或更上面）就交给吸顶层绘制，内联条本身不再画：
            // 交接窗口里两条会同时可见（两条分类栏上下错开）。
            let dock_capsule_top = view.top() + PROFILE_BAR_H + TAB_BAR_PAD_Y;
            inline_pinned = bar_area.top() <= dock_capsule_top + 0.5;
            if !inline_pinned {
                let mut bar_ui = ui.new_child(egui::UiBuilder::new().max_rect(bar_area));
                let (click, _) = folder_bar::chat_bar(
                    &mut bar_ui,
                    &tabs,
                    *tab,
                    settings.folder_style,
                    true,
                    highlight,
                    "profile",
                    folder_bar::Width::FitCentered,
                );
                clicked = click;
            }
            egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: 16,
                    right: 16,
                    top: 12,
                    bottom: 96, // pb-24，保证能滚到标签栏贴顶
                })
                .show(ui, |ui| {
                    ui.set_min_height(content_min);
                    if let Some(t) = data.tabs.get(*tab) {
                        profile_content::tab_content_with_state(ui, data, t.key, state, &mut out);
                    }
                });
        } else {
            ui.add_space(20.0);
            if data.counts_pending() {
                if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
                    eprintln!("[profile-debug] counts_loading_row enter");
                }
                counts_loading_row(ui);
                if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
                    eprintln!("[profile-debug] counts_loading_row done");
                }
            } else {
                if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
                    eprintln!("[profile-debug] no counts pending");
                }
                ui.add_space(30.0);
            }
        }
        // 透明导航栏下资料页铺到屏幕底边：末尾补上系统手势条高度。
        ui.add_space(crate::ui::bottom_scroll_pad(ui));
    });

    if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
        eprintln!("[profile-debug] scroll returned");
    }
    if let Some(i) = clicked {
        *tab = i;
    }

    // 顶部栏滚动进度：0 = 页面顶部（只有返回钮），1 = 身份列刚好停在栏里。
    // 两端位置都只由布局常量决定（昵称行在内容里的静止位置 / 栏内停靠位置），
    // 不依赖首帧测量，`TD_PROFILE_SCROLL` 直接跳到滚动位置也能算对。
    let scroll_offset = scroll_out.state.clamped_offset().y;
    let name_top_at_rest = name_top_at_rest(content_page);
    let dock_name_top = dock_name_top(view);
    let dock_offset = (name_top_at_rest - dock_name_top).max(1.0);
    state.scroll_offset = scroll_offset;
    // 内容整体下移了 top_safe：滚到「原静止位」对应 scroll_offset = TOP_INSET + top_safe。
    let rest_scroll = TOP_INSET + top_safe;
    state.scroll_progress =
        ((scroll_offset - rest_scroll) / (dock_offset - rest_scroll).max(1.0)).clamp(0.0, 1.0);
    let progress = state.scroll_progress;

    // 顶部渐隐带：先铺在滚动内容之上、标签栏与顶部栏控件之下。
    // 停靠后的昵称上面，看起来像「多出来的一块把效果盖掉了」。
    profile_top_fade(ui, page, view, settings, progress);

    // 顶部栏与吸顶标签栏都浮在滚动内容之上：先登记整区不可穿透面，
    // 再画返回 / 身份列 / 更多与标签按钮（子控件压在屏障之上）。
    // 不这样做时点在栏内空白处会落到滚到后面的资料卡按钮 / 链接上。
    if progress > 0.001 {
        let top_bar_block = egui::Rect::from_min_max(
            page.min,
            egui::pos2(page.right(), view.top() + PROFILE_BAR_H),
        );
        let _ = crate::ui::components::touch::block_rect(
            ui,
            top_bar_block,
            ui.scope_id().with("profile_top_bar_block"),
        );
    }

    // 吸顶判断：内联标签栏滚到固定停靠点（顶部栏下沿 + 容器 py-2）后交给吸顶层。
    // 阈值与吸顶条位置用同一个固定停靠点、不随 progress 滑动：滚动早期吸顶条
    // 会出现得比内联条还早，两条同时被用户看到（重复分类栏）。
    if inline_pinned && !data.tabs.is_empty() {
        // 吸顶条与内联条等宽（扣掉竖向滚动条），只重画玻璃胶囊、不铺底色。
        let bar_h = folder_bar::bar_height(settings.folder_style);
        let strip = Rect::from_min_size(
            Pos2::new(view.min.x, view.min.y + PROFILE_BAR_H),
            Vec2::new(
                scroll_out.inner_rect.width().max(1.0),
                bar_h + TAB_BAR_PAD_Y * 2.0,
            ),
        );
        // 吸顶条没有额外背景层（SlidingTabBar 自身是半透明玻璃浮层，z-10）：
        // 吸顶条不铺整条页面底色，避免遮住滚过去的内容。
        let bar_area = Rect::from_min_size(
            Pos2::new(strip.left() + 16.0, strip.top() + TAB_BAR_PAD_Y),
            Vec2::new((strip.width() - 32.0).max(1.0), bar_h),
        );
        let _ = crate::ui::components::touch::block_rect(
            ui,
            strip,
            ui.scope_id().with("profile_sticky_tab_block"),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(bar_area));
        let (click2, _) = folder_bar::chat_bar(
            &mut child,
            &tabs,
            *tab,
            settings.folder_style,
            true,
            highlight,
            "profile_sticky",
            folder_bar::Width::FitCentered,
        );
        if let Some(i) = click2 {
            *tab = i;
        }
    }

    // 顶部栏：默认只有返回钮；滚动后逐渐出现背景、居中标题与「更多」。
    profile_top_bar(TopBarArgs {
        ui,
        data,
        state,
        settings,
        out: &mut out,
        // 顶部栏的身份列静止位置与 hero 同处一份内容坐标（已下移状态栏高度），
        // 否则名称会按未下移的旧位置绘制、叠到头像上。
        page: content_page,
        view,
        content_cx: scroll_out.inner_rect.center().x,
        progress,
    });

    // 共享内容右键菜单（媒体 / 文件 / 链接 / 音乐 / 语音 / GIF 共用一套， showSharedMediaContextMenu）。
    shared_context_menu(ui, state, &mut out);
    profile_more_menu(ui, data, state, settings, &mut out);
    // 资料区信息行的右键复制菜单（用户名 / 简介 / 链接 / 生日 / 位置 / 群组信息…）。
    info_row_menu(ui, state, &mut out);
    if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
        eprintln!("[profile-debug] dialog enter");
    }
    profile_dialog_ui(ui.ctx(), data, state, &mut out, bot_targets);
    if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
        eprintln!("[profile-debug] dialog done");
    }

    // Gram 钱包大卡浮层：资料页滚动区 / 顶部栏之后，用 Area(Foreground) 画在整窗之上，
    // 滚动区裁不到它。收款弹窗再叠在它上面（见 wallet_overlay 末尾）。
    // 法币估值用 TDLib 的 Gram→USD 汇率（settings.wallet_extra.revenue_usd_rate）。
    wallet_overlay(
        ui.ctx(),
        ui.painter(),
        data,
        state,
        settings.wallet_extra.revenue_usd_rate,
        &mut out,
    );

    out
}
