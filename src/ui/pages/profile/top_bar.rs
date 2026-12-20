//! 吸顶顶栏（返回钮 + 停靠身份列 + 渐隐）与文件夹样式的资料页标签栏。

use super::hero::identity_column;
use super::menu::more_menu_rows;
use super::paint::{hero_hover_bg, smoothstep};
use super::state::{ProfileOutcome, ProfileUiAction, ProfileUiState};
use super::{AVATAR, HERO_TOP, IDENTITY_HALF_H, PROFILE_BAR_H, TAB_SLIDE, TOP_FADE_TAIL};
use crate::settings::Settings;
use crate::store::profile::{ProfileData, ProfileKind, ProfileTabKey};
use crate::theme;
use crate::ui::components::folder_bar;
use crate::ui::components::icons::{self, Icon};
use crate::ui::layout::backdrop;
use crate::ui::layout::frost;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Ui, Vec2};

/// 昵称行在滚动内容里的静止位置（页面坐标）。
///
/// hero 的头像中心固定在 `HERO_TOP + AVATAR / 2`，昵称行顶在头像下 12pt；这些全是布局
/// 常量，所以顶部栏可以直接算它，不需要先量一帧。
pub(super) fn name_top_at_rest(page: Rect) -> f32 {
    page.top() + HERO_TOP + AVATAR + 12.0
}

/// 身份列停靠后昵称行的位置：整列（昵称行 + 4 + 状态行）中心对准顶部栏中心。
pub(super) fn dock_name_top(view: Rect) -> f32 {
    view.top() + PROFILE_BAR_H * 0.5 - IDENTITY_HALF_H
}

/// 资料页顶部渐隐带（对齐对话列表页头那一套，不要再往这里加毛玻璃）。
///
/// 两段叠起来，全程没有硬边：
/// 1. 页顶 → 顶部栏下沿铺满 `theme::detail_bg()`（页面底色本身），边界与底色严格同色，
///    肉眼不可见，内容只是被盖住；
/// 2. 栏下沿再铺一条 `0xff → 0` 的渐隐带（`backdrop::paint_cover` 内部按 smoothstep
///    缓动），内容在这里淡出，不会出现「一块磨砂」的下沿。
///
/// 顺序有硬性要求：必须在滚动内容之后、吸顶标签栏与顶部栏控件（返回 / 身份列 / 更多）
/// 之前绘制，否则会把这一块盖掉。
pub(super) fn profile_top_fade(
    ui: &Ui,
    page: Rect,
    view: Rect,
    settings: &Settings,
    progress: f32,
) {
    if progress <= 0.001 {
        return;
    }
    // Android 竖屏无顶部栏：滚动后顶部栏是状态栏 + 顶栏一整片毛玻璃（单 pass 从屏幕顶边
    // 连续模糊到栏下沿 + 渐隐尾），滚动内容从状态栏后面透出；毛玻璃不可用时再走下面的实色兜底。
    let bar_bottom = view.top() + PROFILE_BAR_H * progress;
    let tail = TOP_FADE_TAIL * smoothstep(0.0, 0.35, progress);
    if crate::ui::top_safe_inset(ui.ctx()) > 0.5 && bar_bottom + tail > page.top() + 0.5 {
        let glass = Rect::from_min_max(page.min, Pos2::new(page.right(), bar_bottom + tail));
        let mut pass = frost::BackdropPass::new(glass, 0.0, 24.0);
        pass.coverage_top = 1.0;
        pass.coverage_bottom = 0.0;
        let frosted = ui
            .ctx()
            .data(|d| d.get_temp::<frost::Frost>(frost::handle_id()))
            .is_some_and(|frost| frost.frost_passes(ui, &[pass]));
        if frosted {
            return;
        }
    }
    let tint = theme::detail_bg();
    // 壁纸铺满内容区时，遮罩必须重放同一张卡片上的同一段 uv；拿不到卡片矩形（首帧）
    // 就先不铺——铺错 uv 会在页头下沿露出一条和照片错位的色带。
    let full = backdrop::content_card(ui.ctx()).unwrap_or(page);
    // 遮罩高度跟着滚动进度长出来：页面顶部时一点都不铺，滚到停靠位时铺满栏下沿。
    if bar_bottom > page.top() + 0.5 {
        let head = Rect::from_min_max(page.min, Pos2::new(page.right(), bar_bottom));
        backdrop::paint_cover(backdrop::CoverArgs {
            ui,
            full,
            target: head,
            corners: egui::CornerRadius::ZERO,
            settings,
            content_bg: tint,
            alpha_top: 0xff,
            alpha_bottom: 0xff,
        });
    }
    if tail > 0.5 {
        let fade = Rect::from_min_max(
            Pos2::new(page.left(), bar_bottom),
            Pos2::new(page.right(), bar_bottom + tail),
        );
        backdrop::paint_cover(backdrop::CoverArgs {
            ui,
            full,
            target: fade,
            corners: egui::CornerRadius::ZERO,
            settings,
            content_bg: tint,
            alpha_top: 0xff,
            alpha_bottom: 0,
        });
    }
}

/// `profile_top_bar` 的参数（参数较多，收进结构体）。
pub(super) struct TopBarArgs<'a> {
    pub(super) ui: &'a mut Ui,
    pub(super) data: &'a ProfileData,
    pub(super) state: &'a mut ProfileUiState,
    pub(super) settings: &'a Settings,
    pub(super) out: &'a mut ProfileOutcome,
    pub(super) page: Rect,
    pub(super) view: Rect,
    pub(super) content_cx: f32,
    pub(super) progress: f32,
}

/// 资料页顶部栏（滚动出现，无背景块）：
/// - progress = 0：只有左上角返回钮，没有标题 / 更多；
/// - 向上滚动：身份列跟着内容上浮（昵称收到 16pt），顶到栏内停靠位置后停住成为标题，
///   右侧淡入「更多」下拉菜单入口；顶部栏自己不铺底色（渐隐带见 §profile_top_fade§）。
pub(super) fn profile_top_bar(args: TopBarArgs<'_>) {
    let TopBarArgs {
        ui,
        data,
        state,
        settings,
        out,
        page,
        view,
        content_cx,
        progress,
    } = args;
    let painter = ui.painter().clone();
    let fade = |color: Color32, alpha: f32| {
        Color32::from_rgba_unmultiplied(
            color.r(),
            color.g(),
            color.b(),
            (color.a() as f32 * alpha.clamp(0.0, 1.0)).round() as u8,
        )
    };

    // 「个人资料」根页面没有进入路径，不画返回钮；从会话/联系人/设置进入的详情仍保留。
    if !state.root_tab {
        let back = Rect::from_min_size(view.min + Vec2::new(8.0, 8.0), Vec2::splat(36.0));
        let back_resp = ui.interact(back, ui.scope_id().with("profile_top_back"), Sense::click());
        if back_resp.hovered() {
            painter.circle_filled(back.center(), 18.0, hero_hover_bg());
        }
        icons::paint(
            ui,
            Icon::ArrowLeft,
            Rect::from_center_size(back.center(), Vec2::splat(24.0)),
            theme::text_muted(),
        );
        if back_resp.clicked() {
            state.reset_transient();
            out.push(ProfileUiAction::Back);
        }
    }

    let title = if data.deleted {
        crate::i18n::tr_owned("HiddenName")
    } else {
        data.title.clone()
    };
    let status = if data.kind == ProfileKind::Secret {
        crate::i18n::tr_owned("AccDescrSecretChat")
    } else {
        data.status.clone()
    };
    // 身份列（昵称 + 认证 / 会员徽章 + 状态行）只有这一份：跟着内容一起上浮，
    // 顶到栏内停靠位置后停住。位置 = max(静止位置 - 滚动偏移, 停靠位置)。
    //
    // 这里**不做** hero / 顶部栏两份交叉淡化：两份文字位置对不齐时中途会出现重影，
    // 而 hero 那份又会被顶部渐隐带糊掉（就是「名字被盖掉」的另一个来源）。
    // 只有一份 + 画在渐隐带之上，才能既连续上浮、又始终清晰。
    let loading = title.trim().is_empty() && !data.deleted;
    let name_y = (name_top_at_rest(page) - state.scroll_offset).max(dock_name_top(view));
    identity_column(
        ui,
        data,
        state,
        out,
        &title,
        loading,
        &status,
        content_cx,
        name_y,
        view.width(),
        progress,
        1.0,
    );

    // 「更多」：用户 / 机器人资料展开本页菜单；群 / 频道交给 App 的会话菜单。
    // 群 / 频道的可用项：
    // 已加入或开启了「复制 JSON」调试项才有菜单——「退出 / 删除会话」不依赖管理员身份，
    // 所以这里不能用 can_edit_chat_info 门控（那是「编辑群信息」入口的条件）。
    let has_more = data.is_chat_mode()
        && data.chat_id.is_some()
        && (state.effective_joined(data) || settings.debug_copy_json())
        || (!data.is_chat_mode() && !more_menu_rows(data, settings.debug_copy_json()).is_empty());
    if has_more && progress > 0.02 {
        let more = Rect::from_min_size(
            Pos2::new(view.right() - 8.0 - 36.0, view.top() + 8.0),
            Vec2::splat(36.0),
        );
        // 「更多」与返回钮同高（view 已含顶部留白）。
        let resp = ui.interact(more, ui.scope_id().with("profile_top_more"), Sense::click());
        if resp.hovered() {
            painter.circle_filled(more.center(), 18.0, hero_hover_bg());
        }
        icons::paint(
            ui,
            Icon::MoreHorizontal,
            Rect::from_center_size(more.center(), Vec2::splat(22.0)),
            fade(theme::text_muted(), progress),
        );
        if resp.clicked() {
            if data.is_chat_mode() {
                out.push(ProfileUiAction::More(data.chat_id));
            } else {
                state.more_open = !state.more_open;
                state.more_anchor = Some(Pos2::new(more.left(), more.bottom() + 2.0));
                state.more_just_opened = state.more_open;
            }
        }
    }
}

// ── 标签栏 ─────────────────────────────────────────────────

/// 资料页标签对应的 key。
///
/// 中文原文仍由 store/profile.rs 的 ProfileTabKey::label() 提供，作为语言包缺省兜底。
pub(super) fn tab_key(key: ProfileTabKey) -> &'static str {
    match key {
        ProfileTabKey::Stories => "ProfileStories",
        ProfileTabKey::Archived => "ArchivedStories",
        ProfileTabKey::Gifts => "ProfileGifts",
        ProfileTabKey::Groups => "SharedGroupsTab2",
        ProfileTabKey::Members => "ChannelMembers",
        ProfileTabKey::Media => "SharedMediaTab2",
        ProfileTabKey::Files => "SharedFilesTab2",
        ProfileTabKey::Links => "SharedLinksTab2",
        ProfileTabKey::Music => "SharedMusicTab2",
        ProfileTabKey::Voice => "SharedVoiceTab2",
        ProfileTabKey::Gifs => "SharedGIFsTab2",
    }
}

pub(super) fn tab_icon(key: ProfileTabKey) -> Icon {
    match key {
        ProfileTabKey::Stories | ProfileTabKey::Archived => Icon::Eye,
        ProfileTabKey::Gifts => Icon::Gift,
        ProfileTabKey::Groups | ProfileTabKey::Members => Icon::Users,
        ProfileTabKey::Media | ProfileTabKey::Gifs => Icon::Film,
        ProfileTabKey::Files => Icon::FileText,
        ProfileTabKey::Links => Icon::Link2,
        ProfileTabKey::Music => Icon::Music,
        ProfileTabKey::Voice => Icon::Mic,
    }
}

/// 选中态滑动高亮：是 transform 0.3s；这里按「上一次选中项 → 当前选中项」插值。
pub(super) fn tab_highlight(ui: &Ui, profile_id: i64, active: usize) -> folder_bar::Highlight {
    let slide_id = egui::Id::unique(("profile_tab_slide", profile_id));
    let last_id = egui::Id::unique(("profile_tab_last_active", profile_id));
    let now = ui.input(|i| i.time);
    let last = ui.data(|d| d.get_temp::<usize>(last_id)).unwrap_or(active);
    let mut slide = ui.data(|d| d.get_temp::<(usize, usize, f64)>(slide_id));
    if last != active {
        slide = Some((last, active, now));
        ui.data_mut(|d| d.insert_temp(slide_id, (last, active, now)));
    }
    // 每帧都记住「本帧的选中项」。
    // 只在检测到切换时才写 last_id 会形成死循环：第一次切换时 last_id 还不存在，
    // `unwrap_or(active)` 直接返回新值 → 判定为「没切换」→ 永远不写、也永远不播动画。
    // 对话列表的分组栏由 App 自己的 FolderSwipe 驱动，所以只有资料页分类栏缺动画。
    ui.data_mut(|d| d.insert_temp(last_id, active));
    let out = match slide {
        Some((from, to, start)) if to == active && from != to => {
            let p = (((now - start) / TAB_SLIDE).clamp(0.0, 1.0)) as f32;
            if p >= 1.0 {
                folder_bar::Highlight::at(active)
            } else {
                ui.ctx().request_repaint();
                let e = p * p * (3.0 - 2.0 * p);
                folder_bar::Highlight {
                    from,
                    to: active,
                    t: e,
                }
            }
        }
        _ => folder_bar::Highlight::at(active),
    };
    if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
        eprintln!(
            "[tab-slide] active={active} from={} to={} t={:.3}",
            out.from, out.to, out.t
        );
    }
    out
}

pub(super) fn count_label(n: i32) -> String {
    if n > 999 {
        format!("{}k", n / 1000)
    } else {
        n.to_string()
    }
}
