//! 资料页「动态 / 归档动态」宫格：封面贴图缓存、3:4 等比裁切铺满、圆角遮罩与直播 / 时长角标。

use eframe::egui::{self, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Ui, Vec2};

use crate::store::models::AvatarPhoto;
use crate::store::profile::{ProfileTabKey, StoryTile};
use crate::ui::pages::profile::{ProfileOutcome, ProfileUiAction};

use super::common::{cell_rect, corner_pct, duration_badge, grid_metrics, story_cell_bg};

/// 动态 / 归档动态：3 列 gap 6，单元 aspect-3/4、圆角 8，右下角时长徽标。
#[derive(Default)]
struct StoryCoverTexture {
    path: Option<std::path::PathBuf>,
    texture: Option<egui::TextureHandle>,
    size: [u32; 2],
}

thread_local! {
    /// 动态格封面贴图：按 story_id 缓存，文件落盘后自动换高清（不拉伸，按 3:4 裁切）。
    static STORY_COVERS: std::cell::RefCell<
        std::collections::HashMap<i32, StoryCoverTexture>,
    > = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// 切换账号：动态封面按 story_id 缓存，而 story id 只属于当前账号，必须整体清空。
pub(super) fn reset_covers() {
    STORY_COVERS.with(|covers| covers.borrow_mut().clear());
}

/// 取动态格封面：优先已落盘的完整文件，否则 minithumbnail；都没有返回 None（交给头像管线占位）。
fn story_cover_texture(
    ctx: &egui::Context,
    story_id: i32,
    photo: &AvatarPhoto,
) -> Option<(egui::TextureHandle, [u32; 2])> {
    let path = crate::ui::pages::message::media_cache::resolve_local(
        photo.file_id,
        photo.local_path.as_deref(),
    )
    .filter(|path| path.is_file());
    STORY_COVERS.with(|covers| {
        let mut covers = covers.borrow_mut();
        let entry = covers.entry(story_id).or_default();
        if let Some(path) = path {
            if entry.texture.is_none() || entry.path.as_deref() != Some(path.as_path()) {
                if let Ok(bytes) = std::fs::read(&path) {
                    if let Some((width, height, rgba)) =
                        crate::ui::overlays::story_viewer::decode_story_image(&bytes)
                    {
                        let image = egui::ColorImage::from_rgba_unmultiplied(
                            [width as usize, height as usize],
                            &rgba,
                        );
                        entry.texture = Some(ctx.load_texture(
                            format!("profile-story-cover-{story_id}"),
                            image,
                            egui::TextureOptions::LINEAR,
                        ));
                        entry.size = [width, height];
                        entry.path = Some(path);
                    }
                }
            }
        } else {
            if entry.texture.is_none() {
                if let Some(mini) = photo.mini.as_deref() {
                    // 动态格封面只有 minithumbnail 时同样走磨砂：3:4 的格子会把这几十
                    // 像素的小图横向拉宽，直接放大就是一格马赛克。
                    if let Some((width, height, rgba)) =
                        crate::ui::components::mini_thumb::frosted_rgba(mini)
                    {
                        let image = egui::ColorImage::from_rgba_unmultiplied(
                            [width as usize, height as usize],
                            &rgba,
                        );
                        entry.texture = Some(ctx.load_texture(
                            format!("profile-story-mini-{story_id}"),
                            image,
                            egui::TextureOptions::LINEAR,
                        ));
                        entry.size = [width, height];
                        entry.path = None;
                    }
                }
            }
            if photo.file_id > 0 {
                crate::ui::components::avatars::request_download(
                    photo.file_id,
                    crate::tdlib::queue::Priority::Normal,
                );
            }
        }
        entry.texture.clone().map(|texture| (texture, entry.size))
    })
}

/// 圆角遮罩：图片按矩形铺满后，用背景色补四个角（与手机框同一套扇形算法）。
fn corner_mask(ui: &egui::Ui, rect: Rect, radius: f32, color: egui::Color32) {
    let corners = [
        (
            rect.left_top(),
            egui::pos2(rect.left() + radius, rect.top() + radius),
            180.0_f32,
        ),
        (
            rect.right_top(),
            egui::pos2(rect.right() - radius, rect.top() + radius),
            270.0,
        ),
        (
            rect.right_bottom(),
            egui::pos2(rect.right() - radius, rect.bottom() - radius),
            0.0,
        ),
        (
            rect.left_bottom(),
            egui::pos2(rect.left() + radius, rect.bottom() - radius),
            90.0,
        ),
    ];
    let steps = 6;
    for (corner, center, start) in corners {
        for step in 0..steps {
            let a0 = (start + 90.0 * step as f32 / steps as f32).to_radians();
            let a1 = (start + 90.0 * (step + 1) as f32 / steps as f32).to_radians();
            let p0 = egui::pos2(center.x + radius * a0.cos(), center.y + radius * a0.sin());
            let p1 = egui::pos2(center.x + radius * a1.cos(), center.y + radius * a1.sin());
            ui.painter().add(egui::Shape::convex_polygon(
                vec![corner, p0, p1],
                color,
                egui::Stroke::NONE,
            ));
        }
    }
}

/// 无图占位是灰色空块；真实缩略图由 StoryTile 后续扩展。
pub(super) fn story_grid(
    ui: &mut Ui,
    items: &[StoryTile],
    tab: ProfileTabKey,
    out: &mut ProfileOutcome,
) {
    if items.is_empty() {
        return;
    }
    ui.add_space(24.0);

    const COLS: usize = 3;
    const GAP: f32 = 6.0;
    let (width, cell_w) = grid_metrics(ui, COLS, GAP);
    let cell_h = cell_w * 4.0 / 3.0;
    let rows = items.len().div_ceil(COLS);

    for row in 0..rows {
        let (row_rect, _) = ui.allocate_exact_size(Vec2::new(width, cell_h), Sense::hover());
        for col in 0..COLS {
            let Some(item) = items.get(row * COLS + col) else {
                break;
            };
            let rect = cell_rect(row_rect, col, cell_w, cell_h, GAP);
            let index = row * COLS + col;
            // 离屏格不绘制（高度已由上面 allocate 占好）：动态 / 归档动态可能几十条，
            // 每帧全量贴图 + 圆角遮罩是资料页最贵的一段，滚动时尤其明显。
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let resp = ui.interact(
                rect,
                ui.scope_id().with(("profile_story", tab, index)),
                Sense::click(),
            );
            // 动态格是 `aspect-3/4 rounded-lg bg-gray-200 dark:bg-gray-700`：
            // 有封面就 object-cover 铺满（头像管线按 radius 烘焙圆角，半径 8），
            // 没图时是一个空 div（不画占位图标），也没有悬停遮罩。
            if let Some(photo) = item.photo.as_ref() {
                // 动态格是 3:4，头像管线烘的是方形贴图：直接铺会把它拉长（封面「拉伸」）。
                // 这里按 object-cover 等比裁切铺满，再用背景色补四角圆角。
                match story_cover_texture(ui.ctx(), item.story_id, photo) {
                    Some((texture, size)) => {
                        crate::ui::overlays::story_viewer::paint_cover(ui, rect, &texture, size);
                    }
                    None => {
                        crate::ui::components::avatars::paint(
                            ui,
                            rect,
                            "",
                            0,
                            Some(photo),
                            corner_pct(8.0, cell_w),
                            false,
                            crate::tdlib::queue::Priority::Normal,
                        );
                    }
                }
                corner_mask(ui, rect, 8.0, story_cell_bg());
            } else {
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(8), story_cell_bg());
            }
            // 右下角角标：直播 → 「直播」
            // 视频 → m:ss，照片不显示。
            if item.kind == crate::store::stories::StoryKind::Live {
                story_live_badge(ui, rect);
            } else if item.duration > 0 {
                duration_badge(ui, rect, item.duration, 140);
            }
            if resp.clicked() {
                out.push(ProfileUiAction::OpenStory {
                    archived: tab == ProfileTabKey::Archived,
                    index,
                });
            }
        }
        if row + 1 < rows {
            ui.add_space(GAP);
        }
    }
    ui.add_space(24.0); // 区块 py-6 的下 24
}

/// 动态格右下角的「直播」角标（formatStoryDuration 的 storyContentLive 分支）。
fn story_live_badge(ui: &Ui, cell: Rect) {
    let galley = ui.painter().layout_no_wrap(
        crate::i18n::tr_owned("own.profile.live"),
        FontId::proportional(10.0),
        Color32::WHITE,
    );
    let size = Vec2::new(galley.size().x + 8.0, galley.size().y + 2.0);
    let rect = Rect::from_min_size(
        Pos2::new(cell.right() - 4.0 - size.x, cell.bottom() - 4.0 - size.y),
        size,
    );
    ui.painter()
        .rect_filled(rect, CornerRadius::same(4), Color32::from_black_alpha(140));
    ui.painter()
        .galley(rect.center() - galley.size() * 0.5, galley, Color32::WHITE);
}
