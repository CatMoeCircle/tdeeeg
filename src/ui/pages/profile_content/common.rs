//! 资料页标签内容的公共绘制件：主题配色 / 单行省略文字 / 宫格度量与格式化 / 空态与加载错误行 / tab 判定。

use eframe::egui::{self, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Ui, Vec2};

use crate::store::profile::{MediaKind, ProfileData, ProfileTabKey};
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::settings_kit;
use crate::ui::components::widgets;
use crate::ui::pages::profile::{ProfileOutcome, ProfileUiAction, ProfileUiState};

/// 动态格底：`bg-gray-200 dark:bg-gray-700`。
pub(super) fn story_cell_bg() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgb(0x37, 0x41, 0x51) // gray-700
    } else {
        Color32::from_rgb(0xe5, 0xe7, 0xeb) // gray-200
    }
}

/// 媒体 / GIF 格底：`bg-gray-100 dark:bg-gray-800`。
pub(super) fn media_cell_bg() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgb(0x1f, 0x29, 0x37) // gray-800
    } else {
        Color32::from_rgb(0xf3, 0xf4, 0xf6) // gray-100
    }
}

/// 文件 / 语音 / 音乐缩略底：`bg-gray-100 dark:bg-gray-700`。
pub(super) fn file_thumb_bg() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgb(0x37, 0x41, 0x51) // gray-700
    } else {
        Color32::from_rgb(0xf3, 0xf4, 0xf6) // gray-100
    }
}

/// 列表行悬停底：`hover:bg-gray-100 dark:hover:bg-gray-800`。
pub(super) fn row_hover() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgb(0x1f, 0x29, 0x37) // gray-800
    } else {
        Color32::from_rgb(0xf3, 0xf4, 0xf6) // gray-100
    }
}

/// 行悬停 / 选中底色：**所有**资料页 tab 行（媒体格、文件 / 链接 / 音乐 / 语音、
/// 成员 / 共同群组、动态格）都必须走这里画，圆角跟着行自己的圆角走。
///
/// 行使用 `rounded-xl`（12），hover 也必须使用同圆角并裁剪到行内；
/// 直角底色铺在同一条 rect 上会在卡片圆角处露出缺角高亮。
pub(super) fn row_hover_rect(ui: &Ui, rect: Rect, radius: f32) {
    let radius = radius.max(0.0);
    let clip = Rect::from_min_max(
        Pos2::new(rect.left() + 1.0, rect.top() + 1.0),
        Pos2::new(rect.right() - 1.0, rect.bottom() - 1.0),
    );
    // 裁剪到行内部 1pt：圆角外的像素不铺底色（等价 元素 overflow 裁切）。
    let painter = ui.painter().with_clip_rect(clip);
    painter.rect_filled(rect, CornerRadius::same(radius.round() as u8), row_hover());
}

/// 链接描述 / 站点次要文字：`text-gray-700 dark:text-gray-300`。
pub(super) fn text_secondary() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgb(0xd1, 0xd5, 0xdb) // gray-300
    } else {
        Color32::from_rgb(0x37, 0x41, 0x51) // gray-700（描述用 gray-700）
    }
}

/// 链接卡左上角的蓝底首字母：固定 `bg-blue-500`（不跟主题色）。
pub(super) fn link_tile_blue() -> Color32 {
    Color32::from_rgb(0x3b, 0x82, 0xf6)
}

/// 链接 URL 文字：`text-blue-500 dark:text-blue-400`（不跟主题色）。
pub(super) fn link_url_blue() -> Color32 {
    if theme::is_dark() {
        Color32::from_rgb(0x60, 0xa5, 0xfa)
    } else {
        Color32::from_rgb(0x3b, 0x82, 0xf6)
    }
}

/// 单行截断 + 微粗：`font-semibold`，落到系统真的 Bold 字体面。
pub(super) fn truncated_bold(
    ui: &Ui,
    pos: Pos2,
    text: &str,
    size: f32,
    color: Color32,
    max_w: f32,
) -> Rect {
    truncated_weighted(ui, pos, text, size, color, max_w, theme::TextWeight::Bold)
}

/// 宫格可用宽度与单格宽度：cols 列、列间距 gap，按当前可用宽度均分。
pub(super) fn grid_metrics(ui: &Ui, cols: usize, gap: f32) -> (f32, f32) {
    grid_metrics_for_width(ui.available_width(), cols, gap)
}

pub(super) fn grid_metrics_for_width(width: f32, cols: usize, gap: f32) -> (f32, f32) {
    let gap_total = gap * cols.saturating_sub(1) as f32;
    let cell = ((width - gap_total) / cols.max(1) as f32).max(1.0);
    (width, cell)
}

/// 一行里第 col 格的矩形（行矩形由 allocate_exact_size 给出）。
pub(super) fn cell_rect(row: Rect, col: usize, cell_w: f32, cell_h: f32, gap: f32) -> Rect {
    Rect::from_min_size(
        Pos2::new(row.left() + col as f32 * (cell_w + gap), row.top()),
        Vec2::new(cell_w, cell_h),
    )
}

/// 让实际圆角半径等于 radius：avatar_gradient_fill 的 radius_pct 是相对半宽的百分比。
pub(super) fn corner_pct(radius: f32, side: f32) -> u8 {
    ((radius / (side * 0.5).max(1.0)) * 100.0)
        .round()
        .clamp(1.0, 100.0) as u8
}

/// 左上角锚点的单行省略文字。
pub(super) fn truncated(
    ui: &Ui,
    pos: Pos2,
    text: &str,
    size: f32,
    color: Color32,
    max_w: f32,
) -> Rect {
    truncated_weighted(
        ui,
        pos,
        text,
        size,
        color,
        max_w,
        theme::TextWeight::Regular,
    )
}

/// 同 `truncated`，并指定字重。
pub(super) fn truncated_weighted(
    ui: &Ui,
    pos: Pos2,
    text: &str,
    size: f32,
    color: Color32,
    max_w: f32,
    weight: theme::TextWeight,
) -> Rect {
    if max_w <= 0.0 || text.is_empty() {
        return Rect::from_min_size(pos, Vec2::ZERO);
    }
    let job = ellipsis_job(text, size, color, max_w, weight);
    let galley = ui.painter().layout_job(job);
    let rect = Rect::from_min_size(pos, galley.size());
    ui.painter().galley(pos, galley, color);
    rect
}

fn ellipsis_job(
    text: &str,
    size: f32,
    color: Color32,
    max_w: f32,
    weight: theme::TextWeight,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: theme::font(size, weight),
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_w;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    job
}

/// 黑色半透明圆角时长角标（bg-black/55 或 bg-black/60 + text-[10px] 白字 + 距右下 4）。
pub(super) fn duration_badge(ui: &Ui, cell: Rect, seconds: u32, alpha: u8) {
    let galley = ui.painter().layout_no_wrap(
        fmt_duration(seconds),
        FontId::proportional(10.0),
        Color32::WHITE,
    );
    let size = Vec2::new(galley.size().x + 8.0, galley.size().y + 2.0);
    let rect = Rect::from_min_size(
        Pos2::new(cell.right() - 4.0 - size.x, cell.bottom() - 4.0 - size.y),
        size,
    );
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(4),
        Color32::from_black_alpha(alpha),
    );
    ui.painter()
        .galley(rect.center() - galley.size() * 0.5, galley, Color32::WHITE);
}

/// 链接缩略的首字母（无预览图时的大写首字符，回退到 URL，再回退到 L）。
pub(super) fn first_letter(title: &str, url: &str) -> String {
    let ch = title
        .trim()
        .chars()
        .next()
        .or_else(|| url.trim().chars().next())
        .unwrap_or('L');
    ch.to_uppercase().to_string()
}

/// 时长：m:ss（分不补零、秒补零）。
pub(super) fn fmt_duration(seconds: u32) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// 文件大小：只做 KB 且保留 1 位小数（spec §7.3）；数据里给的是字节。
pub(super) fn fmt_file_size(size_bytes: u64) -> String {
    format!("{:.1} KB", size_bytes as f64 / 1024.0)
}

pub(super) fn tab_is_empty(data: &ProfileData, tab: ProfileTabKey) -> bool {
    match tab {
        ProfileTabKey::Stories => data.stories.is_empty(),
        ProfileTabKey::Archived => data.archived_stories.is_empty(),
        // 礼物加载 / 空态由 ui::components::gift::grid 自己画（「全部礼物」为空时 是纯空白）。
        ProfileTabKey::Gifts => false,
        ProfileTabKey::Groups => data.common_groups.is_empty(),
        ProfileTabKey::Members => data.members.is_empty(),
        ProfileTabKey::Media => data.media.is_empty(),
        ProfileTabKey::Gifs => !data.media.iter().any(|item| item.kind == MediaKind::Gif),
        ProfileTabKey::Files => data.files.is_empty(),
        ProfileTabKey::Links => data.links.is_empty(),
        ProfileTabKey::Music => data.music.is_empty(),
        ProfileTabKey::Voice => data.voice.is_empty(),
    }
}

pub(super) fn tab_has_more(data: &ProfileData, tab: ProfileTabKey) -> bool {
    // 只认服务端给的 next_from_message_id（MediaCollection 同样按分页
    // 游标判断 HasMore）。不能拿标签角标 total_count 跟已加载条数比：角标含被本地
    // 过滤掉的条目时会一直「有更多」，哨兵每帧重新发 LoadMore，加载行永远不消失。
    data.media_cursor.get(&tab).copied().unwrap_or(0) > 0
}

/// 走 `searchChatMessages` 的六个共享媒体标签（其余标签有各自的接口）。
pub(super) fn is_shared_media_tab(tab: ProfileTabKey) -> bool {
    matches!(
        tab,
        ProfileTabKey::Media
            | ProfileTabKey::Files
            | ProfileTabKey::Links
            | ProfileTabKey::Music
            | ProfileTabKey::Voice
            | ProfileTabKey::Gifs
    )
}

pub(super) fn tab_error(
    ui: &mut Ui,
    tab: ProfileTabKey,
    error: &str,
    state: &mut ProfileUiState,
    out: &mut ProfileOutcome,
) {
    ui.add_space(8.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::hover());
    icons::paint(
        ui,
        Icon::ShieldAlert,
        Rect::from_center_size(
            Pos2::new(rect.left() + 14.0, rect.center().y),
            Vec2::splat(18.0),
        ),
        theme::error(),
    );
    truncated(
        ui,
        Pos2::new(rect.left() + 32.0, rect.center().y - 8.0),
        error,
        12.0,
        theme::error(),
        (rect.width() - 92.0).max(24.0),
    );
    let button = Rect::from_center_size(
        Pos2::new(rect.right() - 34.0, rect.center().y),
        Vec2::new(56.0, 28.0),
    );
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(button));
    if settings_kit::small_button(&mut child, &crate::i18n::tr_owned("Retry"), false) {
        state.set_tab_error(tab, None);
        out.push(ProfileUiAction::RetryTab(tab));
    }
}

pub(super) fn loading_more_row(ui: &mut Ui) {
    ui.add_space(12.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::hover());
    widgets::spinner_at(
        ui,
        Rect::from_center_size(
            Pos2::new(rect.center().x - 42.0, rect.center().y),
            Vec2::splat(16.0),
        ),
    );
    widgets::text(
        ui,
        Pos2::new(rect.center().x - 26.0, rect.center().y - 8.0),
        &crate::i18n::tr_owned("Loading"),
        12.0,
        theme::text_faint(),
    );
}

pub(super) fn tab_icon(tab: ProfileTabKey) -> Icon {
    match tab {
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
