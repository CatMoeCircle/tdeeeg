//! 外观页预览绘制：对话窗口 mock、窗口按钮、加载指示器与 emoji 状态。

use crate::settings::LoadingStyle;
use crate::theme;
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Stroke, StrokeKind, Ui, Vec2};

use super::PreviewAccount;

/// 加载指示器预览
/// 几何与动画与 ldrs 一致（见 ui::components::loaders）。
pub(super) fn draw_loader(ui: &Ui, rect: Rect, style: LoadingStyle) {
    crate::ui::components::loaders::paint(
        ui,
        crate::ui::components::loaders::from_loading_style(style),
        rect,
        crate::ui::components::loaders::preview_color(),
        rect.width(),
        Some(0.55),
    );
}

/// 预览窗口右侧的三个窗口按钮（flex items-center gap-1 mr-0.5，
/// 标题栏自身还有 px-2）。依次是 10x1 横线、10x10 方框、9px 关闭叉。
fn paint_window_controls(p: &egui::Painter, bar: Rect, color: Color32) {
    let cy = bar.center().y;
    let stroke = Stroke::new(1.0, color);
    // px-2（8）+ mr-0.5（2）
    let right = bar.right() - 10.0;
    // 关闭：text-[9px] leading-none，按 9x9 画叉
    let cross_cx = right - 4.5;
    p.line_segment(
        [
            Pos2::new(cross_cx - 3.0, cy - 3.0),
            Pos2::new(cross_cx + 3.0, cy + 3.0),
        ],
        stroke,
    );
    p.line_segment(
        [
            Pos2::new(cross_cx - 3.0, cy + 3.0),
            Pos2::new(cross_cx + 3.0, cy - 3.0),
        ],
        stroke,
    );
    // 最大化：w-2.5 h-2.5（10x10）方框 + border，rounded-xs（2）
    let square = Rect::from_min_size(
        Pos2::new(right - 9.0 - 4.0 - 10.0, cy - 5.0),
        Vec2::splat(10.0),
    );
    p.rect_stroke(square, 2.0, stroke, StrokeKind::Inside);
    // 最小化：w-2.5 h-px（10x1）横线
    p.rect_filled(
        Rect::from_min_size(
            Pos2::new(square.left() - 4.0 - 10.0, cy - 0.5),
            Vec2::new(10.0, 1.0),
        ),
        0.0,
        color,
    );
}

/// 导航栏头像位置预览：窗口骨架（标题栏 + 侧栏 + 会话列表 + 聊天详情）。
///
/// 窗口模拟块的几何：
/// 窗口 rounded-lg(8) + border + shadow-sm；标题栏 h-7(28) px-2；内容区高 130；
/// 侧栏 w-10(40) pt-2.5(10) gap-2(8)；会话列表 w-[40%]、行 px-2 py-2 + 头像 24；
/// 聊天头部 h-8(32) px-2.5(10)；消息区 p-2.5(10) 底部对齐 gap-2(8)；输入框 h-6(24)。
pub(super) fn draw_window_mock(
    ui: &Ui,
    rect: Rect,
    titlebar_mode: bool,
    account: &PreviewAccount,
    avatar_radius: u8,
) {
    let win = rect;
    // 预览窗口内的一切都裁在窗口框里：卡片变窄时右侧的按钮/气泡不会溢到卡片留白上。
    let p = ui.painter().with_clip_rect(win.intersect(ui.clip_rect()));
    // 预览里的窗口要能从卡片底色上浮起来：bg-white + rounded-lg + border +
    // shadow-sm（0 1px 2px rgba(0,0,0,.05)）。
    p.add(
        egui::epaint::Shadow {
            offset: [0, 1],
            blur: 2,
            spread: 0,
            color: Color32::from_black_alpha(13),
        }
        .as_shape(win, 8.0),
    );
    p.rect_filled(win, 8.0, theme::card_bg());
    p.rect_stroke(
        win,
        8.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );

    // ── 标题栏 h-7（28）：px-2、bg-gray-50 / dark:bg-gray-800、border-b ──
    let bar_h = 28.0;
    let bar = Rect::from_min_size(win.min, Vec2::new(win.width(), bar_h));
    p.rect_filled(
        bar,
        CornerRadius {
            nw: 8,
            ne: 8,
            sw: 0,
            se: 0,
        },
        theme::settings_bg(),
    );
    p.rect_filled(
        Rect::from_min_size(
            Pos2::new(bar.left(), bar.bottom() - 1.0),
            Vec2::new(bar.width(), 1.0),
        ),
        0.0,
        theme::divider(),
    );

    // 左侧组：flex items-center gap-1.5（6）
    let mut x = bar.left() + 8.0;
    let cy = bar.center().y;
    // 默认模式：emoji 状态在应用名左侧（w-7 h-7，仅 Premium 显示）
    if !titlebar_mode {
        if let Some(chip) = mock_emoji_status(ui, Pos2::new(x, cy - 14.0), account) {
            x = chip.right() + 6.0;
        }
    }
    // 应用名：text-[10px] font-medium text-gray-500
    let title = p.layout_no_wrap(
        "TDEEEG".to_owned(),
        egui::FontId::proportional(10.0),
        theme::text_muted(),
    );
    let title_w = title.size().x;
    p.galley(
        Pos2::new(x, cy - title.size().y * 0.5),
        title,
        theme::text_muted(),
    );
    x += title_w + 6.0;
    if titlebar_mode {
        // spacer w-1.5（6），前后各一个 gap-1.5
        x += 6.0 + 6.0;
        // Avatar w-4 h-4（16）+ 名称 text-[10px]
        let avatar = Rect::from_min_size(Pos2::new(x, cy - 8.0), Vec2::splat(16.0));
        crate::ui::components::avatars::paint(
            ui,
            avatar,
            account.name,
            account.accent,
            account.photo,
            avatar_radius.min(100),
            false,
            crate::tdlib::queue::Priority::Low,
        );
        x += 16.0 + 6.0;
        let name = if account.name.trim().is_empty() {
            crate::i18n::tr_owned("own.web.me_34f201bc")
        } else {
            account.name.to_string()
        };
        let name_g = p.layout_no_wrap(
            name.to_owned(),
            egui::FontId::proportional(10.0),
            theme::text_primary(),
        );
        p.galley(
            Pos2::new(x, cy - name_g.size().y * 0.5),
            name_g.clone(),
            theme::text_primary(),
        );
        x += name_g.size().x + 6.0;
        // 头像组右侧的 emoji 状态
        let _ = mock_emoji_status(ui, Pos2::new(x, cy - 14.0), account);
    }
    paint_window_controls(&p, bar, theme::text_faint());

    // ── 内容区（高 130）：侧栏 + 会话列表 + 聊天详情 ──
    let content = Rect::from_min_size(
        Pos2::new(win.left(), bar.bottom()),
        Vec2::new(win.width(), 130.0),
    );

    // 侧栏：w-10（40）、border-r、pt-2.5（10）、gap-2（8）
    let side = Rect::from_min_size(content.min, Vec2::new(40.0, content.height()));
    p.rect_filled(side, 0.0, theme::settings_bg());
    p.rect_filled(
        Rect::from_min_size(
            Pos2::new(side.right() - 1.0, side.top()),
            Vec2::new(1.0, side.height()),
        ),
        0.0,
        theme::divider(),
    );
    if !titlebar_mode {
        let avatar = Rect::from_min_size(
            Pos2::new(side.center().x - 16.0, side.top() + 10.0),
            Vec2::splat(32.0),
        );
        crate::ui::components::avatars::paint(
            ui,
            avatar,
            account.name,
            account.accent,
            account.photo,
            avatar_radius.min(100),
            false,
            crate::tdlib::queue::Priority::Low,
        );
    }
    // 导航图标占位：w-6 h-6（24）rounded-md（6），间距 8
    let tile_y = if titlebar_mode {
        side.top() + 10.0
    } else {
        side.top() + 10.0 + 32.0 + 8.0
    };
    for i in 0..2 {
        p.rect_filled(
            Rect::from_min_size(
                Pos2::new(side.center().x - 12.0, tile_y + i as f32 * 32.0),
                Vec2::splat(24.0),
            ),
            6.0,
            theme::divider(),
        );
    }

    // 会话列表：w-[40%]（相对窗口宽度）
    let list = Rect::from_min_size(
        Pos2::new(side.right(), content.top()),
        Vec2::new(win.width() * 0.4, content.height()),
    );
    p.rect_filled(
        Rect::from_min_size(
            Pos2::new(list.right() - 1.0, list.top()),
            Vec2::new(1.0, list.height()),
        ),
        0.0,
        theme::divider(),
    );
    for i in 0..4 {
        // 行高：py-2（8x2）+ 头像 24 + border-b（1）= 41
        let row = Rect::from_min_size(
            Pos2::new(list.left(), list.top() + i as f32 * 41.0),
            Vec2::new(list.width(), 41.0),
        );
        if row.top() >= list.bottom() {
            break;
        }
        if i == 0 {
            p.rect_filled(row, 0.0, theme::settings_bg());
        }
        p.rect_filled(
            Rect::from_min_size(
                Pos2::new(row.left(), row.bottom() - 1.0),
                Vec2::new(row.width(), 1.0),
            ),
            0.0,
            theme::divider(),
        );
        // 行内：px-2（8）+ 头像 w-6 h-6（24）+ gap-2（8）
        let av = Rect::from_min_size(
            Pos2::new(row.left() + 8.0, row.top() + 8.0),
            Vec2::splat(24.0),
        );
        p.circle_filled(av.center(), 12.0, theme::divider());
        let text_x = row.left() + 8.0 + 24.0 + 8.0;
        let text_w = (row.width() - 16.0 - 24.0 - 8.0).max(10.0);
        let title_w = text_w * if i == 0 { 0.55 } else { 0.4 };
        p.rect_filled(
            Rect::from_min_size(Pos2::new(text_x, row.top() + 11.0), Vec2::new(title_w, 8.0)),
            4.0,
            theme::divider(),
        );
        p.rect_filled(
            Rect::from_min_size(Pos2::new(text_x, row.top() + 23.0), Vec2::new(text_w, 6.0)),
            4.0,
            theme::divider(),
        );
    }

    // 聊天详情：flex-1 min-w-0
    let detail = Rect::from_min_max(Pos2::new(list.right(), content.top()), content.max);
    // 聊天头部：h-8（32）、px-2.5（10）、border-b
    let dh = Rect::from_min_size(detail.min, Vec2::new(detail.width(), 32.0));
    p.rect_filled(
        Rect::from_min_size(
            Pos2::new(dh.left(), dh.bottom() - 1.0),
            Vec2::new(dh.width(), 1.0),
        ),
        0.0,
        theme::divider(),
    );
    // 头像 w-5 h-5（20）
    p.circle_filled(
        Pos2::new(dh.left() + 10.0 + 10.0, dh.center().y),
        10.0,
        theme::divider(),
    );
    // 标题 / 副标题：ml-1.5（6）、space-y-1（4）
    let title_x = dh.left() + 10.0 + 20.0 + 6.0;
    p.rect_filled(
        Rect::from_min_size(
            Pos2::new(title_x, dh.center().y - 9.0),
            Vec2::new(64.0, 8.0),
        ),
        4.0,
        theme::divider(),
    );
    p.rect_filled(
        Rect::from_min_size(
            Pos2::new(title_x, dh.center().y + 3.0),
            Vec2::new(40.0, 6.0),
        ),
        4.0,
        theme::divider(),
    );
    // 右侧两个 w-3 h-3（12）圆点：gap-2（8），右边距 px-2.5（10）
    for i in 0..2 {
        p.circle_filled(
            Pos2::new(dh.right() - 16.0 - i as f32 * 20.0, dh.center().y),
            6.0,
            theme::divider(),
        );
    }

    // 消息区：flex-1 p-2.5（10）flex-col justify-end gap-2（8）
    let body = Rect::from_min_max(
        Pos2::new(detail.left() + 10.0, dh.bottom()),
        Pos2::new(detail.right() - 10.0, content.bottom() - 10.0),
    );
    // 输入框：h-6（24）rounded-lg（8）+ border
    let input = Rect::from_min_size(
        Pos2::new(body.left(), body.bottom() - 24.0),
        Vec2::new(body.width(), 24.0),
    );
    p.rect_filled(input, 8.0, theme::settings_bg());
    p.rect_stroke(
        input,
        8.0,
        Stroke::new(1.0, theme::divider()),
        StrokeKind::Inside,
    );
    // 自己气泡：rounded-lg rounded-br-sm，px-2.5 py-1.5，单行 h-1.5 w-12（6x48）
    let out_w = 68.0_f32.min(body.width() * 0.4);
    let out = Rect::from_min_size(
        Pos2::new(body.right() - out_w, input.top() - 8.0 - 18.0),
        Vec2::new(out_w, 18.0),
    );
    p.rect_filled(
        out,
        CornerRadius {
            nw: 8,
            ne: 8,
            sw: 8,
            se: 2,
        },
        theme::hover_bg(),
    );
    p.rect_filled(
        Rect::from_min_size(
            Pos2::new(out.left() + 10.0, out.center().y - 3.0),
            Vec2::new(48.0, 6.0),
        ),
        4.0,
        theme::divider(),
    );
    // 他人气泡：rounded-lg rounded-bl-sm，两行 6x96 / 6x64，头像 w-4 h-4（16）
    let in_bottom = out.top() - 8.0;
    let in_left = body.left() + 16.0 + 6.0;
    let in_rect = Rect::from_min_max(
        Pos2::new(in_left, in_bottom - 28.0),
        Pos2::new(in_left + 116.0, in_bottom),
    );
    p.rect_filled(
        in_rect,
        CornerRadius {
            nw: 8,
            ne: 8,
            sw: 2,
            se: 8,
        },
        theme::hover_bg(),
    );
    for (dy, w) in [(0.0_f32, 96.0_f32), (10.0, 64.0)] {
        p.rect_filled(
            Rect::from_min_size(
                Pos2::new(in_rect.left() + 10.0, in_rect.top() + 6.0 + dy),
                Vec2::new(w, 6.0),
            ),
            4.0,
            theme::divider(),
        );
    }
    p.circle_filled(
        Pos2::new(body.left() + 8.0, in_bottom - 8.0),
        8.0,
        theme::divider(),
    );
}

/// 预览窗口标题栏里的 emoji 状态槽：28x28 槽位、
/// 内容 22px；只有 Premium 用户才显示。
fn mock_emoji_status(ui: &Ui, min: Pos2, account: &PreviewAccount) -> Option<Rect> {
    if !account.premium {
        return None;
    }
    let rect = Rect::from_min_size(min, Vec2::splat(28.0));
    let icon = Rect::from_center_size(rect.center(), Vec2::splat(22.0));
    let painted = account
        .emoji_status
        .map(|id| crate::ui::components::emoji::paint_cached(ui, id, icon))
        .unwrap_or(false);
    if !painted {
        crate::ui::components::tg_icons::paint(
            ui,
            crate::ui::components::tg_icons::TgIcon::Star,
            icon,
            theme::brand(),
        );
    }
    Some(rect)
}
