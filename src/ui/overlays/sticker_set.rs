//! 贴纸包详情弹窗：点击消息里的贴纸后打开。
//!
//! 结构：标题栏 + 「更多」菜单、贴纸网格、
//! 底部添加 / 移除按钮。动作只返回 [StickerSetAction]，TDLib 请求由 App 执行；
//! 分享链接必须走 `getInternalLink(internalLinkTypeStickerSet)`，不在本地拼
//! `t.me/addstickers/...`。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use eframe::egui::{self, Color32, Pos2, Rect, Sense, Ui, Vec2};
use serde_json::Value;

use crate::data::icons::Icon;
use crate::store::media_files;
use crate::store::message::StickerFormat;
use crate::tdlib::queue::Priority;
use crate::theme;
use crate::ui::components::context_menu::{ContextMenu, Menu, MenuItem};
use crate::ui::components::settings_kit::{self, ModalChoice};
use crate::ui::components::{
    icons, sticker as sticker_render, sticker_grid::GridTgsAnimator, widgets,
};

/// 贴纸包详情里的一个贴纸格。
#[derive(Debug, Clone, Default)]
pub struct StickerSetSticker {
    pub file_id: i32,
    pub thumb_file_id: i32,
    pub local_path: Option<PathBuf>,
    pub thumb_path: Option<PathBuf>,
    pub format: StickerFormat,
    pub width: i32,
    pub height: i32,
    pub emoji: String,
    pub premium: bool,
}

/// `getStickerSet` 的展示模型。
#[derive(Debug, Clone, Default)]
pub struct StickerSetData {
    pub id: i64,
    pub title: String,
    pub name: String,
    pub is_installed: bool,
    pub is_archived: bool,
    pub is_custom_emoji: bool,
    pub stickers: Vec<StickerSetSticker>,
}

impl StickerSetData {
    /// 解析 TDLib `stickerSet` 回包。`@type` 不对 / 没有 id 时返回 None。
    pub fn from_tdlib(update: &Value) -> Option<Self> {
        if update.get("@type").and_then(Value::as_str) != Some("stickerSet") {
            return None;
        }
        let id = crate::store::models::int_field(update, "id")?;
        let stickers = update
            .get("stickers")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(sticker_from_json)
            .collect();
        Some(Self {
            id,
            title: update
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            name: update
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            is_installed: update
                .get("is_installed")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            is_archived: update
                .get("is_archived")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            is_custom_emoji: update
                .pointer("/sticker_type/@type")
                .and_then(Value::as_str)
                == Some("stickerTypeCustomEmoji"),
            stickers,
        })
    }
}

fn sticker_from_json(sticker: &Value) -> Option<StickerSetSticker> {
    let file = sticker.get("sticker").filter(|file| !file.is_null())?;
    let file_id = crate::store::models::int_field(file, "id")? as i32;
    if file_id <= 0 {
        return None;
    }
    let thumb_file = sticker.pointer("/thumbnail/file").filter(|file| !file.is_null());
    let thumb_file_id = thumb_file
        .and_then(|file| crate::store::models::int_field(file, "id"))
        .unwrap_or(0) as i32;
    let format = match sticker
        .pointer("/format/@type")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "stickerFormatTgs" => StickerFormat::Tgs,
        "stickerFormatWebp" => StickerFormat::Webp,
        "stickerFormatWebm" => StickerFormat::Webm,
        _ => StickerFormat::Unknown,
    };
    Some(StickerSetSticker {
        file_id,
        thumb_file_id,
        local_path: crate::store::models::local_path_from_file(file),
        thumb_path: thumb_file.and_then(crate::store::models::local_path_from_file),
        format,
        width: crate::store::models::int_at(sticker, "/width").unwrap_or(0) as i32,
        height: crate::store::models::int_at(sticker, "/height").unwrap_or(0) as i32,
        emoji: sticker
            .get("emoji")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        premium: sticker
            .pointer("/full_type/premium_animation")
            .is_some_and(|animation| !animation.is_null()),
    })
}

/// 详情弹窗返回给 App 的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StickerSetAction {
    Close,
    ToggleInstalled {
        set_id: i64,
        install: bool,
    },
    Share {
        set_id: i64,
    },
    CopyLink {
        set_id: i64,
    },
}

/// 贴纸包详情弹窗的 UI 状态。App 负责把 TDLib 回包写进这里。
pub struct StickerSetUi {
    open: bool,
    set_id: i64,
    loading: bool,
    busy: bool,
    error: Option<String>,
    data: Option<StickerSetData>,
    set_rev: u64,
    link_rev: u64,
    menu: ContextMenu,
    menu_slot: Rc<RefCell<Option<StickerSetAction>>>,
    renderer: sticker_render::MediaAssetRenderer,
    grid_anim: Option<GridTgsAnimator>,
}

impl Default for StickerSetUi {
    fn default() -> Self {
        Self {
            open: false,
            set_id: 0,
            loading: false,
            busy: false,
            error: None,
            data: None,
            set_rev: 0,
            link_rev: 0,
            menu: ContextMenu::new(),
            menu_slot: Rc::new(RefCell::new(None)),
            renderer: sticker_render::MediaAssetRenderer::new(),
            grid_anim: None,
        }
    }
}

impl StickerSetUi {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn data(&self) -> Option<&StickerSetData> {
        self.data.as_ref()
    }

    /// 详情里有会动的贴纸（TGS / WebM）：弹窗打开期间主循环至少保持 30fps，
    /// 不因为缩略图 / 贴纸下载排队而落到 100ms 的下载档。
    pub fn wants_animation_frames(&self) -> bool {
        self.open
            && (self.loading
                || self.data.as_ref().is_some_and(|data| {
                    data.stickers.iter().any(|sticker| {
                        matches!(sticker.format, StickerFormat::Tgs | StickerFormat::Webm)
                    })
                }))
    }

    /// 打开一个贴纸包并发起 `getStickerSet`；返回请求队列 key。
    pub fn begin_load(&mut self, set_id: i64) -> String {
        self.set_rev = self.set_rev.wrapping_add(1);
        self.open = true;
        self.set_id = set_id;
        self.loading = true;
        self.busy = false;
        self.error = None;
        self.data = None;
        self.menu.close();
        self.menu_slot.borrow_mut().take();
        self.grid_anim = None;
        format!("sticker_dialog_set:{set_id}:{}", self.set_rev)
    }

    /// 改动安装状态后重新拉取；返回新的请求 key。
    pub fn begin_reload(&mut self) -> Option<String> {
        if !self.open || self.set_id <= 0 {
            return None;
        }
        self.set_rev = self.set_rev.wrapping_add(1);
        self.busy = true;
        self.error = None;
        Some(format!("sticker_dialog_set:{}:{}", self.set_id, self.set_rev))
    }

    pub fn apply_set(&mut self, set_id: i64, rev: u64, data: StickerSetData) {
        if !self.open || self.set_id != set_id || rev != self.set_rev {
            return;
        }
        self.loading = false;
        self.busy = false;
        self.error = None;
        self.data = Some(data);
    }

    pub fn fail_set(&mut self, set_id: i64, rev: u64, message: String) {
        if !self.open || self.set_id != set_id || rev != self.set_rev {
            return;
        }
        self.loading = false;
        self.busy = false;
        self.error = Some(message);
        self.data = None;
    }

    pub fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
    }

    pub fn set_error(&mut self, message: impl Into<String>) {
        self.error = Some(message.into());
        self.loading = false;
        self.busy = false;
    }

    /// 生成 `getInternalLink` 请求 key；链接用途编进 key 便于回包分流。
    pub fn begin_link(&mut self, purpose: &str) -> Option<String> {
        let data = self.data.as_ref()?;
        if self.set_id <= 0 || data.name.trim().is_empty() {
            return None;
        }
        self.link_rev = self.link_rev.wrapping_add(1);
        Some(format!(
            "sticker_dialog_link:{}:{}:{purpose}",
            self.set_id, self.link_rev
        ))
    }

    /// 请求回包是否仍属于当前详情页 / 当前一次链接请求。
    pub fn accepts_link(&self, set_id: i64, rev: u64) -> bool {
        self.open && self.set_id == set_id && self.link_rev == rev
    }

    pub fn finish_link(&mut self) {
        // 链接回包已经处理完；当前详情页的代次仍靠 link_rev 判定。
    }

    pub fn close(&mut self) {
        self.open = false;
        self.set_id = 0;
        self.loading = false;
        self.busy = false;
        self.error = None;
        self.data = None;
        self.menu.close();
        self.menu_slot.borrow_mut().take();
        self.grid_anim = None;
    }

    #[cfg(feature = "demo")]
    pub fn open_demo(&mut self, set_id: i64) {
        let _ = self.begin_load(set_id);
        self.loading = false;
        self.data = Some(demo_data(set_id));
    }

    #[cfg(feature = "demo")]
    pub fn toggle_demo_installed(&mut self) {
        if let Some(data) = self.data.as_mut() {
            data.is_installed = !data.is_installed;
        }
    }

    /// 每帧绘制弹窗与分享选择器，返回业务动作。
    pub fn show(&mut self, ctx: &egui::Context) -> Vec<StickerSetAction> {
        let mut actions = Vec::new();
        if !self.open {
            return actions;
        }

        let title = self
            .data
            .as_ref()
            .map(|data| data.title.clone())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| crate::i18n::tr_own("贴纸"));
        let loading = self.loading;
        let busy = self.busy;
        let error = self.error.clone();
        let menu_enabled = self
            .data
            .as_ref()
            .is_some_and(|data| !data.name.trim().is_empty());
        let installed = self.data.as_ref().is_some_and(|data| data.is_installed);
        let count = self
            .data
            .as_ref()
            .map(|data| data.stickers.len())
            .unwrap_or(0);
        let set_id = self.set_id;
        let header_anchor = Rc::new(Cell::new(None::<Rect>));
        let footer_action = Cell::new(None::<StickerSetAction>);
        let needs_grid = self.data.as_ref().is_some_and(|data| {
            data.stickers
                .iter()
                .any(|sticker| sticker.format == StickerFormat::Tgs)
        });
        if needs_grid && self.grid_anim.is_none() {
            self.grid_anim = Some(GridTgsAnimator::new());
        }

        // 数据 / 渲染器的借用只覆盖弹窗这一小段；之后要改 self.menu / link 状态。
        {
            let data = self.data.as_ref();
            let renderer = &self.renderer;
            let grid_anim = self.grid_anim.as_mut();
            let header = menu_enabled.then(|| {
                let header_anchor = header_anchor.clone();
                move |ui: &mut Ui| {
                    let (rect, response) =
                        ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
                    response
                        .clone()
                        .on_hover_text(crate::i18n::tr("More", "更多"));
                    if response.hovered() {
                        ui.painter()
                            .circle_filled(rect.center(), 16.0, theme::list_hover());
                    }
                    icons::paint(
                        ui,
                        Icon::MoreHorizontal,
                        Rect::from_center_size(rect.center(), Vec2::splat(18.0)),
                        theme::text_muted(),
                    );
                    if response.clicked() {
                        header_anchor.set(Some(rect));
                    }
                }
            });
            let outcome = settings_kit::modal_dialog_spec_with_header(
                ctx,
                settings_kit::ModalSpec::new("sticker-set-dialog", &title, 512.0),
                header,
                |ui| {
                    if let Some(data) = data {
                        paint_grid(ui, renderer, grid_anim, data);
                    } else if let Some(message) = error.as_deref() {
                        dialog_note(ui, message, theme::error());
                    } else if loading {
                        dialog_loading(ui);
                    } else {
                        dialog_note(
                            ui,
                            &crate::i18n::tr("AddStickersNotFound", "未找到贴纸"),
                            theme::text_muted(),
                        );
                    }
                },
                Some(|ui: &mut Ui| {
                    if data.is_some() {
                        let label = if installed {
                            crate::i18n::tr("Remove", "移除")
                        } else {
                            crate::i18n::tr("AddStickers", "添加贴纸")
                        };
                        let label = format!("{label} {count}");
                        let clicked = if installed {
                            settings_kit::button_danger(ui, &label, !busy)
                        } else {
                            settings_kit::button_enabled(ui, &label, true, !busy)
                        };
                        if clicked {
                            footer_action.set(Some(StickerSetAction::ToggleInstalled {
                                set_id,
                                install: !installed,
                            }));
                        }
                    }
                    ModalChoice::None
                }),
            );
            if outcome.closed {
                actions.push(StickerSetAction::Close);
            }
        }

        if let Some(action) = footer_action.take() {
            actions.push(action);
        }

        if let Some(rect) = header_anchor.take() {
            if self.menu.is_open() {
                self.menu.close();
            } else {
                self.open_more_menu(ctx, rect, set_id);
            }
        }
        let _ = self.menu.show(ctx);
        if let Some(run) = self.menu.take_action() {
            run();
        }
        if let Some(action) = self.menu_slot.borrow_mut().take() {
            actions.push(action);
        }

        actions
    }

    fn open_more_menu(&mut self, ctx: &egui::Context, anchor: Rect, set_id: i64) {
        if !self.data.as_ref().is_some_and(|data| !data.name.trim().is_empty()) {
            return;
        }
        self.menu_slot.borrow_mut().take();
        let share_slot = self.menu_slot.clone();
        let copy_slot = self.menu_slot.clone();
        let menu = Menu::new()
            .width(190.0)
            .item(
                MenuItem::new(crate::i18n::tr("ShareFile", "分享"), move || {
                    *share_slot.borrow_mut() = Some(StickerSetAction::Share { set_id });
                })
                .icon(Icon::Share2),
            )
            .item(
                MenuItem::new(crate::i18n::tr("CopyLink", "复制链接"), move || {
                    *copy_slot.borrow_mut() = Some(StickerSetAction::CopyLink { set_id });
                })
                .icon(Icon::Link2),
            );
        self.menu.open_at_element(ctx, menu, anchor);
    }
}

fn dialog_loading(ui: &mut Ui) {
    ui.add_space(24.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 48.0), Sense::hover());
    widgets::spinner_at(
        ui,
        Rect::from_center_size(rect.center(), Vec2::splat(28.0)),
    );
    let text = crate::i18n::tr("Loading", "加载中");
    let g = ui
        .painter()
        .layout_no_wrap(text.clone(), egui::FontId::proportional(12.0), theme::text_faint());
    ui.painter().galley(
        Pos2::new(rect.center().x - g.size().x * 0.5, rect.bottom() - 4.0),
        g,
        theme::text_faint(),
    );
    ui.add_space(24.0);
}

fn dialog_note(ui: &mut Ui, text: &str, color: Color32) {
    ui.add_space(32.0);
    ui.vertical_centered(|ui| {
        ui.label(egui::RichText::new(text).size(13.0).color(color));
    });
    ui.add_space(32.0);
}

fn paint_grid(
    ui: &mut Ui,
    renderer: &sticker_render::MediaAssetRenderer,
    mut grid_anim: Option<&mut GridTgsAnimator>,
    data: &StickerSetData,
) {
    let columns: usize = if data.is_custom_emoji { 8 } else { 5 };
    let tile = if data.is_custom_emoji { 40.0 } else { 64.0 };
    let gap_y = if data.is_custom_emoji { 4.0 } else { 8.0 };
    let width = ui.available_width();
    // 每列均分正文宽度，
    // 贴纸在列内居中；不是用固定 gap 把整行挤窄。
    let column_w = width / columns as f32;
    let mut active_tgs = HashMap::new();

    for row in data.stickers.chunks(columns) {
        let (row_rect, _) = ui.allocate_exact_size(Vec2::new(width, tile), Sense::hover());
        for (column, item) in row.iter().enumerate() {
            let rect = Rect::from_min_size(
                Pos2::new(
                    row_rect.left()
                        + column as f32 * column_w
                        + (column_w - tile).max(0.0) * 0.5,
                    row_rect.top(),
                ),
                Vec2::splat(tile),
            );
            if let Some(path) = paint_sticker_tile(
                ui,
                renderer,
                grid_anim.as_deref_mut(),
                item,
                rect,
            ) {
                let resolution = (tile * ui.ctx().pixels_per_point())
                    .round()
                    .clamp(32.0, 64.0) as u32;
                active_tgs.insert(path, resolution);
            }
        }
        ui.add_space(gap_y);
    }
    if let Some(grid_anim) = grid_anim {
        grid_anim.set_active(active_tgs);
    }
}

fn paint_sticker_tile(
    ui: &Ui,
    renderer: &sticker_render::MediaAssetRenderer,
    grid_anim: Option<&mut GridTgsAnimator>,
    item: &StickerSetSticker,
    tile: Rect,
) -> Option<PathBuf> {
    if !ui.is_rect_visible(tile) {
        return None;
    }

    let (w, h) = (item.width.max(1) as f32, item.height.max(1) as f32);
    let scale = (tile.width() / w).min(tile.height() / h);
    let rect = Rect::from_center_size(tile.center(), Vec2::new(w * scale, h * scale));

    let body = ready_path(item.local_path.as_ref(), item.file_id);
    let thumb = ready_path(item.thumb_path.as_ref(), item.thumb_file_id);
    let mut painted = false;
    let mut async_tgs = None;
    // TGS 走后台播放器；UI 线程只上传最新帧。缩略图负责首帧到达前垫底。
    if item.format == StickerFormat::Tgs {
        if let Some(path) = body.as_deref() {
            if let Some(grid_anim) = grid_anim {
                painted = grid_anim.paint(ui, path, rect);
            }
            async_tgs = Some(path.to_path_buf());
        }
    } else if let Some(path) = body.as_deref() {
        painted = renderer.paint_sticker_set_path(ui, path, rect);
    }
    if !painted {
        if let Some(path) = thumb.as_deref() {
            // 缩略图是静态 WebP：只解码首帧，不额外建 TGS 播放器。
            painted = renderer.paint_static_path(ui, path, rect);
        }
    }
    if !painted {
        sticker_render::paint_placeholder(ui, rect, Some(item.file_id));
    }

    if thumb.is_none() && item.thumb_file_id > 0 {
        crate::ui::components::avatars::request_download(item.thumb_file_id, Priority::High);
    }
    // 详情网格要播放动画，缩略图就绪后仍需要整份贴纸本体。只对当前可见格请求，
    // 所以滚动出视口的格子不会提前下载。
    if body.is_none() && item.file_id > 0 {
        crate::ui::components::avatars::request_download(item.file_id, Priority::High);
    }

    if item.premium {
        let badge = Rect::from_center_size(
            Pos2::new(tile.right() - 8.0, tile.bottom() - 8.0),
            Vec2::splat(12.0),
        );
        ui.painter()
            .circle_filled(badge.center(), 6.0, Color32::from_black_alpha(115));
        icons::paint(
            ui,
            Icon::Star,
            Rect::from_center_size(badge.center(), Vec2::splat(8.0)),
            Color32::WHITE,
        );
    }
    async_tgs
}

fn ready_path(explicit: Option<&PathBuf>, file_id: i32) -> Option<PathBuf> {
    explicit
        .filter(|path| path.is_file())
        .cloned()
        .or_else(|| media_files::get(file_id).filter(|path| path.is_file()))
}

#[cfg(feature = "demo")]
fn demo_data(set_id: i64) -> StickerSetData {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let assets = [
        "AutoDelete.tgs",
        "BusinessBots.tgs",
        "BusinessLocation.tgs",
        "ChangeNumber.tgs",
        "ChatListFolders.tgs",
        "ChatListNewFolder.tgs",
        "DisableSharing.tgs",
        "TwoFactorSetupCode.tgs",
        "TwoFactorSetupHint.tgs",
        "TwoFactorSetupIntro.tgs",
        "TwoFactorSetupMail.tgs",
        "AuthorizationStateWaitCode.tgs",
        "AuthorizationStateWaitEmailAddress.tgs",
        "AuthorizationStateWaitEmailCode.tgs",
        "AuthorizationStateWaitPassword.tgs",
    ];
    let stickers = assets
        .iter()
        .enumerate()
        .map(|(index, name)| StickerSetSticker {
            file_id: 0,
            thumb_file_id: 0,
            local_path: Some(root.join("assets").join("animations").join(name)),
            format: StickerFormat::Tgs,
            width: 512,
            height: 512,
            emoji: "🙂".to_owned(),
            premium: index < 3,
            ..Default::default()
        })
        .collect();
    StickerSetData {
        id: set_id,
        title: "tdeeeg 示例贴纸".to_owned(),
        name: "tdeeeg_demo".to_owned(),
        is_installed: false,
        is_archived: false,
        is_custom_emoji: false,
        stickers,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::Path;

    fn update() -> Value {
        json!({
            "@type": "stickerSet",
            "id": 777,
            "title": "Cats",
            "name": "cats",
            "is_installed": true,
            "is_archived": false,
            "sticker_type": { "@type": "stickerTypeRegular" },
            "stickers": [{
                "@type": "sticker",
                "id": 5,
                "set_id": 777,
                "width": 512,
                "height": 256,
                "emoji": "🐱",
                "format": { "@type": "stickerFormatTgs" },
                "full_type": {
                    "@type": "stickerFullTypeRegular",
                    "premium_animation": { "@type": "file", "id": 99 }
                },
                "thumbnail": {
                    "@type": "thumbnail",
                    "file": {
                        "@type": "file",
                        "id": 6,
                        "local": {
                            "path": "C:/tdeeeg/thumb.webp",
                            "is_downloading_completed": true
                        }
                    }
                },
                "sticker": {
                    "@type": "file",
                    "id": 7,
                    "local": {
                        "path": "C:/tdeeeg/sticker.tgs",
                        "is_downloading_completed": true
                    }
                }
            }]
        })
    }

    #[test]
    fn parses_sticker_set_grid_and_premium_badge() {
        let data = StickerSetData::from_tdlib(&update()).expect("stickerSet");
        assert_eq!(data.id, 777);
        assert_eq!(data.title, "Cats");
        assert!(data.is_installed);
        assert_eq!(data.stickers.len(), 1);
        let sticker = &data.stickers[0];
        assert_eq!(sticker.file_id, 7);
        assert_eq!(sticker.thumb_file_id, 6);
        assert_eq!(sticker.format, StickerFormat::Tgs);
        assert_eq!((sticker.width, sticker.height), (512, 256));
        assert!(sticker.premium);
        assert_eq!(
            sticker.local_path.as_deref(),
            Some(Path::new("C:/tdeeeg/sticker.tgs"))
        );
    }

    #[test]
    fn rejects_non_sticker_set_replies() {
        assert!(StickerSetData::from_tdlib(&json!({ "@type": "error" })).is_none());
        assert!(StickerSetData::from_tdlib(&json!({ "@type": "stickerSet" })).is_none());
    }

    #[test]
    fn detail_animation_frames_follow_sticker_format() {
        let mut ui = StickerSetUi::default();
        let _ = ui.begin_load(777);
        let mut data = StickerSetData::from_tdlib(&update()).expect("stickerSet");
        ui.apply_set(777, 1, data.clone());
        assert!(ui.wants_animation_frames(), "TGS 详情页必须保持动画帧");

        data.stickers[0].format = StickerFormat::Webp;
        ui.apply_set(777, 1, data);
        assert!(
            !ui.wants_animation_frames(),
            "全静态贴纸不需要常驻动画帧"
        );

        ui.close();
        assert!(!ui.wants_animation_frames(), "关闭后不能继续要动画帧");
    }

    #[test]
    fn stale_set_and_link_responses_are_ignored() {
        let mut ui = StickerSetUi::default();
        let key = ui.begin_load(9);
        assert_eq!(key, "sticker_dialog_set:9:1");
        ui.apply_set(9, 1, StickerSetData::from_tdlib(&update()).expect("set"));
        let link_key = ui.begin_link("copy").expect("link key");
        assert_eq!(link_key, "sticker_dialog_link:9:1:copy");
        ui.set_busy(true);
        ui.apply_set(9, 2, StickerSetData::from_tdlib(&update()).expect("set"));
        assert!(ui.data().is_some(), "旧代次回包不能清掉当前数据");
        assert!(ui.busy, "旧代次回包不能清掉 busy");
        assert!(!ui.accepts_link(9, 0));
        assert!(ui.accepts_link(9, 1));
    }
}
