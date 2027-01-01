//! 资料页 hero：头像 / 昵称身份列 / 操作按钮排 / 删除账号头像 / 动作分发。

use super::paint::{
    action_tile_bg, action_tile_fg, action_tile_hover_bg, galley_w, paint_text, smoothstep,
};
use super::state::{ProfileOutcome, ProfileUiAction, ProfileUiState};
use super::{ACTION, AVATAR, HERO_TOP, RATING_BADGE};
use crate::store::profile::{ProfileData, ProfileKind};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::tg_icons::{self, TgIcon};
use crate::ui::components::widgets;
use eframe::egui::{self, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

// ── hero ────────────────────────────────────────────────────

/// 画自定义 emoji（消息文本 / 资料页共用同一份 UI 线程纹理注册表）。
///
/// 未缓存返回 `false`；`ui::components::emoji::paint_cached` 会把 id 登记进 missing 队列，
/// App 下一帧的 `take_missing_custom_emojis` 会去 `getCustomEmojiStickers` + 下载，
/// 下载完成后再回来就画在弹出的位置上。返回 false 时调用方画兜底图形。
fn paint_custom_emoji(ui: &Ui, emoji_id: i64, rect: Rect) -> bool {
    let painted = crate::ui::components::emoji::paint_cached(ui, emoji_id, rect);
    if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
        eprintln!("[profile-debug] paint_custom_emoji id={emoji_id} painted={painted}");
    }
    painted
}

pub(super) fn hero(
    ui: &mut Ui,
    data: &ProfileData,
    state: &mut ProfileUiState,
    out: &mut ProfileOutcome,
) {
    if std::env::var_os("TD_PROFILE_DEBUG").is_some() {
        eprintln!("[profile-debug] hero enter");
    }
    let width = ui.available_width();
    let has_actions = !data.is_self();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, hero_height(data)), Sense::hover());
    let cx = rect.center().x;

    // 返回钮 / 顶部栏统一画在滚动内容之外的 overlay（见 §profile_top_bar§）：
    // 默认状态它在同一个位置，滚动后随顶部栏一起固定在页顶。

    // hero 没有编辑入口（只有返回钮 + 头像/昵称/状态/按钮排），
    // 编辑资料统一走设置页 → 编辑资料，这里不画右上角铅笔。

    let avatar_center = Pos2::new(cx, rect.top() + HERO_TOP + AVATAR * 0.5);
    let avatar_rect = Rect::from_center_size(avatar_center, Vec2::splat(AVATAR));
    // 有没有故事环只问数据层的单一判定（[ProfileData::shows_story_ring]）：
    // 它看的是服务端**活跃**动态，不是「动态」tab 里的历史动态——后者永远有内容，
    // 拿它当条件就会给没有活跃动态的人也画一圈环（Stories.Count == 0 → Clear()）。
    let has_stories = data.shows_story_ring();
    // 故事环：外径 96、描边 2、空隙 2 → 头像收成 88；
    // 未读绿→蓝渐变、已读 30% 灰、直播红。
    // 一个用户多条动态时，环按条数分段（ActiveStoriesSegments：未读段渐变、
    // 已读段灰，段间留空隙）；条数缺失（资料还没拉到 chatActiveStories）时退回整圈。
    let ring_state = has_stories.then(|| {
        let segments = data.story_segments.max(1);
        crate::ui::components::story_ring::RingState::segmented(
            data.story_unread,
            data.story_live,
            segments,
            data.story_unread_segments,
        )
    });
    let inner_avatar = if crate::ui::components::story_ring::paint(ui, avatar_rect, ring_state, 100)
    {
        crate::ui::components::story_ring::avatar_rect(avatar_rect, AVATAR)
    } else {
        avatar_rect
    };
    if data.deleted {
        // Avatar 的 deletedAccount：归档灰渐变 + Telegram 符号字体删除账号字形，不是主题色渐变。
        crate::ui::components::avatars::paint_deleted(ui, avatar_rect, 100);
    } else if has_stories {
        crate::ui::components::avatars::paint(
            ui,
            inner_avatar,
            &data.title,
            data.accent,
            data.photo.as_ref(),
            100,
            false,
            crate::tdlib::queue::Priority::High,
        );
    } else {
        crate::ui::components::avatars::paint(
            ui,
            avatar_rect,
            &data.title,
            data.accent,
            data.photo.as_ref(),
            100,
            false,
            crate::tdlib::queue::Priority::High,
        );
    }
    // 头像点击：有头像时打开头像查看器（用户资料页可在查看器里滚动看历史头像）；
    // 没有头像但有活跃动态时保留原来的「点环看动态」；两者都没有就不做可点击假入口。
    // 有头像又有动态时优先看头像，动态仍从「动态」标签进入。
    // demo 构建没有真实历史头像回包：允许点开头像查看器看样例布局（只用于样式截图）。
    let can_open_avatar = !data.deleted && (data.photo.is_some() || cfg!(feature = "demo"));
    if can_open_avatar || has_stories {
        let resp = ui
            .interact(
                avatar_rect,
                ui.scope_id().with("profile_stories"),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        // 头像按钮没有额外悬停描边（StoryRing 只在有动态时画一圈）。
        if resp.clicked() {
            if can_open_avatar {
                out.push(ProfileUiAction::OpenAvatar);
            } else if has_stories {
                out.push(ProfileUiAction::OpenStory {
                    archived: false,
                    index: 0,
                });
            }
        }
    }

    let title = if data.deleted {
        crate::i18n::tr_owned("HiddenName")
    } else {
        data.title.clone()
    };
    let loading = title.trim().is_empty() && !data.deleted;
    let name_y = avatar_center.y + AVATAR * 0.5 + 12.0;
    let status_y = name_y + 36.0;
    // 昵称行（含认证 / 会员 / 角色徽章）与状态行是同一个「身份列」，只由顶部栏那一份
    // 图层绘制（见 §profile_top_bar§）：hero 不再重复画一遍，否则滚动中会出现两份名字。
    if loading {
        let skeleton = Rect::from_center_size(Pos2::new(cx, name_y + 15.0), Vec2::new(140.0, 24.0));
        ui.painter().rect_filled(skeleton, 8.0, theme::divider());
        let skeleton = Rect::from_center_size(Pos2::new(cx, name_y + 45.0), Vec2::new(90.0, 12.0));
        ui.painter().rect_filled(skeleton, 6.0, theme::divider());
    }

    if has_actions {
        let actions = actions_for(data, state);
        let tiles_w =
            actions.len() as f32 * ACTION + (actions.len().saturating_sub(1)) as f32 * 8.0;
        let mut x = cx - tiles_w * 0.5;
        // 状态行 text-sm 行高 20 + mt-5 20。
        let y = status_y + 40.0;
        for (i, button) in actions.iter().enumerate() {
            let tile = Rect::from_min_size(Pos2::new(x, y), Vec2::splat(ACTION));
            let resp = ui.interact(
                tile,
                ui.scope_id().with(("profile_action", i)),
                Sense::click(),
            );
            let (bg, fg) = if resp.hovered() {
                (action_tile_hover_bg(), action_tile_fg())
            } else {
                (action_tile_bg(38), action_tile_fg())
            };
            // 磁贴是圆角 16：底色必须裁剪到 tile 内
            // 否则 hover 换色时圆角外会被相邻磁贴 / 滚动区裁出直角边。
            ui.painter()
                .with_clip_rect(tile)
                .rect_filled(tile, 16.0, bg);
            icons::paint(
                ui,
                button.icon,
                Rect::from_center_size(
                    Pos2::new(tile.center().x, tile.top() + 23.0),
                    Vec2::splat(20.0),
                ),
                fg,
            );
            let label = crate::i18n::tr(button.key, button.fallback);
            let label_g =
                ui.painter()
                    .layout_no_wrap(label.clone(), FontId::proportional(11.0), fg);
            ui.painter().galley(
                Pos2::new(tile.center().x - label_g.size().x * 0.5, tile.top() + 37.0),
                label_g,
                fg,
            );
            if resp.clicked() {
                let anchor = resp.interact_pointer_pos().unwrap_or_else(|| tile.center());
                handle_action(button.action, data, state, anchor, out);
            }
            x += ACTION + 8.0;
        }
    }
}

pub(super) fn hero_height(data: &ProfileData) -> f32 {
    HERO_TOP
        + AVATAR
        + 12.0
        + 32.0
        + 4.0
        + 20.0
        + if data.is_self() { 0.0 } else { 20.0 + ACTION }
        + 12.0
}

/// 资料页「身份列」：昵称行（昵称 + 认证 / 会员 / 角色徽章）和状态行。
///
/// hero 与顶部栏共用这一套绘制，只是传进来的基准位置和缩放不同：
/// - hero：按内容坐标画在头像下方，随滚动自然上移，最后一段淡出；
/// - 顶部栏：位置被钳在栏中心，淡入后在顶部停住（见 §profile_top_bar§）。
///
/// `name_y` 是昵称行顶（h1 行顶），状态行固定在它下面 36pt。
/// 秘密聊天锁标识的单一判定：只有 `ProfileKind::Secret` 在昵称左侧画锁。
///
/// 会话列表（`chat_list/row.rs`）与消息页头（`message/header.rs`）已经画过同一枚
/// `Icon::Lock`；资料页也必须绘制同一枚锁。判定来源与 `page.rs` 的
/// 「秘密聊天卡」分支同源（`data.kind == ProfileKind::Secret`），不另造 is_secret()。
pub(super) fn shows_secret_lock(kind: ProfileKind) -> bool {
    kind == ProfileKind::Secret
}

/// 昵称右侧是否画认证蓝 V：机构认证 emoji 已占认证位、或角色身份（开发者 / 贡献者 /
/// 官方群组）存在时都不画。角色身份的原认证位改由应用图标 + 角标占据（见 role_badge）。
/// 宽度计算与绘制共用这一判定，避免「计了蓝 V 宽却不画」或「画了蓝 V 却没计宽」。
pub(super) fn shows_verified_blue(verified: bool, has_verify_emoji: bool, has_role: bool) -> bool {
    verified && !has_verify_emoji && !has_role
}

pub(super) fn identity_column(
    ui: &mut Ui,
    data: &ProfileData,
    state: &mut ProfileUiState,
    out: &mut ProfileOutcome,
    title: &str,
    loading: bool,
    status: &str,
    cx: f32,
    name_y: f32,
    width: f32,
    progress: f32,
    alpha: f32,
) {
    if loading || alpha <= 0.005 {
        return;
    }
    // 整列一起淡（调用方用 ui.scope + set_opacity 包住），徽章 / 状态行不会比昵称先消失。
    let name_y = name_y.ceil();
    let scam_label = crate::i18n::tr("ScamMessage", "ScamMessage");
    let fake_label = crate::i18n::tr("FakeMessage", "虚假");
    let verify_w = if !data.deleted && data.verify_emoji.is_some() {
        26.0
    } else {
        0.0
    };
    let role = data.role_badge.filter(|_| !data.deleted);
    // 角色身份（开发者 / 贡献者 / 官方群组）不再画认证蓝 V：原认证位留给角色徽标
    // （应用图标 + 角标），所以蓝 V 的宽度与绘制都在 role 存在时让位，避免同一槽位算两遍。
    let blue_w = if !data.deleted
        && shows_verified_blue(data.verified, data.verify_emoji.is_some(), role.is_some())
    {
        24.0
    } else {
        0.0
    };
    let scam_w = if !data.deleted && data.scam {
        6.0 + galley_w(ui, &scam_label, 12.0) + 10.0
    } else {
        0.0
    };
    let fake_w = if !data.deleted && data.fake {
        6.0 + galley_w(ui, &fake_label, 12.0) + 10.0
    } else {
        0.0
    };
    let premium_w = if !data.deleted && data.premium {
        30.0
    } else {
        0.0
    };
    let role_w = if role.is_some() { 24.0 } else { 0.0 };
    // 锁宽必须算进 extras：否则昵称的换行宽度按「没有锁」算，徽章会压到被截断的
    // 昵称上（昵称 max_width 与徽章起点共用同一套 extras * scale）。
    let lock_w = if shows_secret_lock(data.kind) {
        16.0 + 4.0
    } else {
        0.0
    };
    let extras = verify_w + blue_w + scam_w + fake_w + premium_w + role_w + lock_w;
    // 昵称随滚动从 24pt 收到 16pt（与顶部栏标题同一公式，交接时大小一致）。
    let name_size = 24.0 - 8.0 * smoothstep(0.55, 1.0, progress);
    // 徽章随之等比缩小，昵称行高度始终由文字决定。
    let scale = name_size / 24.0;
    let mut name_job = egui::text::LayoutJob::single_section(
        title.to_owned(),
        egui::TextFormat {
            // `text-2xl font-bold`：落到系统真的 Bold 面（egui 的 FontId 没有字重）。
            font_id: theme::bold_font(name_size),
            color: theme::text_primary(),
            ..Default::default()
        },
    );
    name_job.wrap.max_width = (width - 32.0 - extras * scale).max(24.0);
    name_job.wrap.max_rows = 1;
    name_job.wrap.break_anywhere = true;
    name_job.wrap.overflow_character = Some('…');
    let name_g = ui.painter().layout_job(name_job);
    let row_h = name_g.size().y;
    let total = name_g.size().x + extras * scale;
    let mut bx = cx - total * 0.5;
    let chip_y = name_y + 15.0 * scale;

    // 秘密聊天：昵称左侧锁（会话列表 / 消息页头同款）。
    // 与其它徽章共用同一条基线 chip_y，尺寸随昵称缩放；画完右移 bx，
    // 让认证 emoji / 蓝 V / 昵称整体接到锁右边。
    if shows_secret_lock(data.kind) {
        let lock = Rect::from_center_size(
            Pos2::new(bx + 8.0 * scale, chip_y),
            Vec2::splat(16.0 * scale),
        );
        // 与会话列表 row.rs 的锁同色（theme::ONLINE_GREEN）：资料页 / 消息页头 / 会话列表
        // 三处秘密锁统一成绿色，不再各自用 text_muted。
        icons::paint(ui, Icon::Lock, lock, theme::ONLINE_GREEN);
        bx += 20.0 * scale;
    }

    if let Some(emoji_id) = data.verify_emoji.filter(|_| !data.deleted) {
        let chip = Rect::from_center_size(
            Pos2::new(bx + 10.0 * scale, chip_y),
            Vec2::splat(20.0 * scale),
        );
        // 机构认证用 20px 自定义 emoji（CustomEmojiInline），并替代蓝 V。
        // App 的自定义 emoji 渲染器还没落地时回退蓝 V 印章，不留空洞。
        if !paint_custom_emoji(ui, emoji_id, chip) {
            // 纹理未就绪退回蓝 V 印章（印章 + 白勾）。
            tg_icons::paint_verified(
                ui,
                Rect::from_center_size(chip.center(), Vec2::splat(18.0 * scale)),
                theme::verified_blue(),
            );
        }
        let resp = ui.interact(
            chip,
            ui.scope_id().with(("profile_verify_emoji", emoji_id)),
            Sense::hover(),
        );
        if let Some(description) = data.verify_title.as_deref() {
            resp.on_hover_text(description);
        }
        bx += 26.0 * scale;
    }

    let name_pos = Pos2::new(bx, name_y + 2.0 * scale);
    ui.painter()
        .galley(name_pos, name_g.clone(), theme::text_primary());
    bx += name_g.size().x + 6.0 * scale;

    if !data.deleted
        && shows_verified_blue(data.verified, data.verify_emoji.is_some(), role.is_some())
    {
        // 蓝 V：`text-lg` = 18（印章 + 白勾），槽位 24。非角色身份继续显示；
        // 角色身份已在下面用应用图标 + 角标占据同一槽位。
        tg_icons::paint_verified(
            ui,
            Rect::from_center_size(
                Pos2::new(bx + 9.0 * scale, chip_y),
                Vec2::splat(18.0 * scale),
            ),
            theme::verified_blue(),
        );
        bx += 24.0 * scale;
    }
    if !data.deleted && data.scam {
        bx = paint_badge_pill_scaled(ui, bx, name_y, &scam_label, scale);
    }
    if !data.deleted && data.fake {
        bx = paint_badge_pill_scaled(ui, bx, name_y, &fake_label, scale);
    }
    if !data.deleted && data.premium {
        let chip = Rect::from_center_size(
            Pos2::new(bx + 12.0 * scale, chip_y),
            Vec2::splat(24.0 * scale),
        );
        let resp = ui.interact(
            chip,
            ui.scope_id().with("profile_emoji_status"),
            if data.is_self() {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        if resp.hovered() {
            ui.painter()
                .circle_filled(chip.center(), 12.0 * scale, theme::brand_soft());
        }
        // 纯会员无 emoji 状态时给 ⭐ 槽位加 lng_premium_summary_title 悬浮说明。
        let resp = if data.emoji_status.is_none() {
            resp.on_hover_text(crate::i18n::tr_owned("own.profile.premium"))
        } else {
            resp
        };
        // 有 emoji 状态时画 22px 自定义 emoji（CustomEmojiInline）
        // 纯会员画 emoji-status 星。渲染器未接线 / 文件未下载时回退星标。
        let emoji_painted = data
            .emoji_status
            .map(|emoji_id| {
                paint_custom_emoji(
                    ui,
                    emoji_id,
                    Rect::from_center_size(chip.center(), Vec2::splat(22.0 * scale)),
                )
            })
            .unwrap_or(false);
        if !emoji_painted {
            if data.emoji_status.is_some() {
                ui.painter()
                    .circle_filled(chip.center(), 11.0 * scale, theme::brand_softer());
                widgets::text(
                    ui,
                    Pos2::new(chip.center().x - 6.0 * scale, chip.center().y - 8.0 * scale),
                    "★",
                    13.0 * scale,
                    theme::brand(),
                );
            } else {
                tg_icons::paint(ui, TgIcon::Premium, chip, Color32::WHITE);
            }
        }
        if data.is_self() && resp.clicked() {
            state.open_emoji_status(data, chip);
            out.push(ProfileUiAction::LoadEmojiStatuses);
        }
        bx += 30.0 * scale;
    }
    if let Some(kind) = role {
        // 角色徽标：应用图标 18pt（与原认证印章同槽 24pt）+ 右下角身份角标；
        // 悬浮出提示，点击弹 toast（toast::info），与蓝 V 互斥。
        crate::ui::components::role_badge::show(ui, kind, bx, chip_y, scale);
    }

    // 状态行：h1 行高 32（text-2xl）+ mt-1 4 → 状态行顶；缩放时行距一起收。
    let status_y = name_y + row_h + 4.0 * scale;
    let status_size = 14.0 * scale;
    // 评级徽章：等级图形 24pt，与状态文字同一行居中，
    // 右侧 gap 6pt（Tailwind `gap-1.5`）。等级 0 / 没有评级时不占位（控件此时尺寸为 0）。
    // 徽章不依赖状态文字：状态为空（比如隐藏了最后上线）时徽章自己居中显示。
    let rating = data.rating_level.filter(|level| *level != 0);
    let has_status = !status.trim().is_empty();
    if has_status || rating.is_some() {
        let status_g = has_status.then(|| {
            ui.painter().layout_no_wrap(
                status.to_owned(),
                FontId::proportional(status_size),
                theme::text_muted(),
            )
        });
        let text_w = status_g.as_ref().map(|g| g.size().x).unwrap_or(0.0);
        let text_h = status_g.as_ref().map(|g| g.size().y).unwrap_or(0.0);
        let gap = if status_g.is_some() { 6.0 } else { 0.0 } * scale;
        let badge_side = RATING_BADGE * scale;
        let rating_w = if rating.is_some() {
            badge_side + gap
        } else {
            0.0
        };
        let row_h = text_h.max(badge_side);
        let total = text_w + rating_w;
        let mut sx = cx - total * 0.5;
        if let Some(level) = rating {
            let badge = Rect::from_min_size(
                Pos2::new(sx, status_y + (row_h - badge_side) * 0.5),
                Vec2::splat(badge_side),
            );
            crate::ui::components::rating_badge::paint(ui, level, badge, theme::text_muted());
            sx += rating_w;
        }
        // 状态行只有「评级徽章 + 状态文字」，没有在线绿点
        // （在线与否已由「在线 / 最后上线 …」文案表达）。
        if let Some(status_g) = status_g {
            ui.painter().galley(
                Pos2::new(sx, status_y + (row_h - text_h) * 0.5),
                status_g,
                theme::text_muted(),
            );
        }
    }
}

/// 认证 / 诈骗 / 虚假胶囊徽章；`scale` 让它在顶部栏里跟着昵称一起缩。
fn paint_badge_pill_scaled(ui: &Ui, x: f32, name_y: f32, label: &str, scale: f32) -> f32 {
    let w = (galley_w(ui, label, 12.0) + 10.0) * scale;
    let r = Rect::from_min_size(
        Pos2::new(x, name_y + 6.0 * scale),
        Vec2::new(w, 20.0 * scale),
    );
    ui.painter().rect_stroke(
        r,
        2.0 * scale,
        Stroke::new(1.0, theme::error()),
        StrokeKind::Inside,
    );
    paint_text(
        ui,
        Pos2::new(x + 5.0 * scale, name_y + 8.0 * scale),
        label,
        12.0 * scale,
        theme::error(),
        f32::INFINITY,
    );
    x + w + 6.0 * scale
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProfileAction {
    Message,
    Call,
    ToggleMute,
    Search,
    More,
    OpenChat,
    Join,
    Discuss,
    Edit,
    Report,
}

pub(super) struct ActionButton {
    pub(super) action: ProfileAction,
    pub(super) key: &'static str,
    pub(super) fallback: &'static str,
    pub(super) icon: Icon,
}

pub(super) fn actions_for(data: &ProfileData, state: &ProfileUiState) -> Vec<ActionButton> {
    let button = |action, key, fallback: &'static str, icon| ActionButton {
        action,
        key,
        fallback,
        icon,
    };
    // 秘密聊天（chatMode 但 kind=secret）的操作排与用户模式同一组——
    // 消息 / 通话 / 通知 / 搜索 / 更多，没有「加入 / 讨论 / 编辑 / 举报」。
    if data.is_chat_mode() && data.kind != ProfileKind::Secret {
        let mut v = Vec::new();
        if state.effective_joined(data) {
            v.push(button(
                ProfileAction::OpenChat,
                if data.is_channel() {
                    "VoipGroupOpenChannel"
                } else {
                    "VoipGroupOpenGroup"
                },
                if data.is_channel() {
                    "OpenChannel2"
                } else {
                    "OpenGroup2"
                },
                Icon::MessageSquare,
            ));
        } else {
            v.push(button(
                ProfileAction::Join,
                "ChannelJoin2",
                "GroupJoin",
                Icon::MessageSquare,
            ));
        }
        let muted = data.muted;
        v.push(button(
            ProfileAction::ToggleMute,
            // 静音态用 PlayerAudioUnmute（中文语言包=「取消静音」，与列表右键菜单同键）；
            // ChatsUnmute / UnmuteNotifications 在 zh-hans 里是「开启通知」，与铃铛图标语义冲突。
            if muted { "PlayerAudioUnmute" } else { "ChatsMute" },
            if muted { "PlayerAudioUnmute" } else { "Mute" },
            if muted { Icon::BellOff } else { Icon::Bell },
        ));
        if data.is_channel() && state.has_discussion {
            v.push(button(
                ProfileAction::Discuss,
                "ViewDiscussion",
                "ViewDiscussion",
                Icon::Users,
            ));
        }
        // 有改信息权限 → 「编辑」；否则 → 「举报」。非管理员**完全不渲染**编辑入口，不是置灰。
        // 举报还要过数据层的 can_report
        // （V1：入口可见性 = 权限判定，不按 kind 近似）。
        // 既不能编辑、也不能举报时这一格是空的（下面还有单独的「更多」），
        // 不画点了没反应的假按钮（V2）。
        if data.can_edit_chat_info() {
            v.push(button(
                ProfileAction::Edit,
                "ChannelEdit",
                "Edit",
                Icon::Pencil,
            ));
        } else if data.can_report() {
            v.push(button(
                ProfileAction::Report,
                "ReportChat",
                "Report2",
                Icon::Flag,
            ));
        }
        v.push(button(
            ProfileAction::More,
            "PremiumMore",
            "PremiumMore",
            Icon::MoreHorizontal,
        ));
        v
    } else {
        let muted = data.muted;
        vec![
            button(
                ProfileAction::Message,
                "VoipGroupOpenChat",
                "AccDescrOpenChat",
                Icon::Send,
            ),
            button(ProfileAction::Call, "Call", "Call", Icon::PhoneCall),
            button(
                ProfileAction::ToggleMute,
                if muted { "PlayerAudioUnmute" } else { "ChatsMute" },
                if muted { "PlayerAudioUnmute" } else { "Mute" },
                if muted { Icon::BellOff } else { Icon::Bell },
            ),
            button(ProfileAction::Search, "Search", "Search", Icon::Search),
            button(
                ProfileAction::More,
                "PremiumMore",
                "PremiumMore",
                Icon::MoreHorizontal,
            ),
        ]
    }
}

pub(super) fn handle_action(
    action: ProfileAction,
    data: &ProfileData,
    state: &mut ProfileUiState,
    anchor: Pos2,
    out: &mut ProfileOutcome,
) {
    let chat_id = data.chat_id;
    match action {
        ProfileAction::Message => {
            if let Some(chat_id) = chat_id {
                out.push(ProfileUiAction::OpenChat(chat_id));
            } else {
                out.push(ProfileUiAction::StartChat(data.id));
            }
        }
        ProfileAction::OpenChat => {
            if let Some(chat_id) = chat_id {
                out.push(ProfileUiAction::OpenChat(chat_id));
            }
        }
        ProfileAction::Call => {
            out.push(ProfileUiAction::Call(chat_id));
            // 通话（VoIP）未实现，提示必须说人话，不写「待 App 接线」这种开发者口吻。
            out.note = Some(crate::i18n::tr_owned(
                "own.profile.calls_aren_t_supported_yet",
            ));
        }
        ProfileAction::ToggleMute => {
            out.push(ProfileUiAction::ToggleMute(chat_id));
        }
        ProfileAction::Search => {
            out.push(ProfileUiAction::Search(chat_id));
        }
        ProfileAction::More => {
            if data.is_chat_mode() {
                // 频道/群组：沿用 App 的会话菜单（本页只把动作交给 App）。
                out.push(ProfileUiAction::More(chat_id));
            } else {
                // 用户/机器人：openMoreMenu 是资料页自己的菜单，直接在本页展开。
                state.more_open = !state.more_open;
                state.more_anchor = Some(anchor);
                state.more_just_opened = state.more_open;
            }
        }
        ProfileAction::Join => {
            if let Some(chat_id) = chat_id {
                state.joined_override = Some(true);
                out.push(ProfileUiAction::Join(chat_id));
            }
        }
        ProfileAction::Discuss => {
            out.push(ProfileUiAction::Discuss(chat_id));
        }
        ProfileAction::Edit => {
            // 第二层防御（第一层是 actions_for 不渲染入口）：动作本身也不许
            // 越过权限判定，否则别处误发这个动作就能直达编辑页。
            if !data.can_edit_chat_info() {
                return;
            }
            if let Some(chat_id) = chat_id {
                out.push(ProfileUiAction::EditChat(chat_id));
            }
        }
        ProfileAction::Report => {
            // 第二层防御（第一层是 actions_for 的 can_report）：没有权限就不产出动作。
            if !data.can_report() {
                return;
            }
            if let Some(chat_id) = chat_id {
                out.push(ProfileUiAction::Report(chat_id));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::models::{ChatItem, ChatKind};

    fn group_profile(muted: bool) -> ProfileData {
        let mut item = ChatItem {
            id: 7,
            title: "XiaoQvan的交流群".to_owned(),
            kind: ChatKind::Group,
            supergroup_id: Some(70),
            ..ChatItem::default()
        };
        item.muted = muted;
        crate::store::profile::for_chat(&item)
    }

    fn mute_button(data: &ProfileData) -> ActionButton {
        let state = ProfileUiState::default();
        actions_for(data, &state)
            .into_iter()
            .find(|button| button.action == ProfileAction::ToggleMute)
            .expect("群资料页应有通知按钮")
    }

    #[test]
    fn muted_group_uses_unmute_label_and_bell_off() {
        let button = mute_button(&group_profile(true));
        assert_eq!(button.key, "PlayerAudioUnmute");
        assert_eq!(button.icon, Icon::BellOff);
    }

    #[test]
    fn unmuted_group_uses_mute_label_and_bell() {
        let button = mute_button(&group_profile(false));
        assert_eq!(button.key, "ChatsMute");
        assert_eq!(button.icon, Icon::Bell);
    }
}
