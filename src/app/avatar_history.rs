//! 资料页头像查看器：点击头像打开大图，滚轮 / 方向键 / 左右按钮在历史头像之间切换。
//!
//! 数据来源是 `getUserProfilePhotos`（`chatPhotos`，最多 100 张）。历史头像列表只在
//! 打开查看器时按需请求，按用户 id 缓存在这里，不塞进 `ProfileData` / `ChatStore`，
//! 避免和资料页首屏、头像下载链路互相拖累。群 / 频道没有历史头像接口，只展示当前头像。

use std::collections::HashMap;

use eframe::egui::{self, Ui};
use serde_json::Value;

use crate::store::models::AvatarPhoto;
use crate::store::profile::{ProfileData, ProfileKind};
use crate::tdlib::queue::Priority;
use crate::ui::overlays::avatar_viewer::{AvatarViewData, AvatarViewerAction, AvatarViewerUi};
use crate::ui::pages::message::media_cache::{self, LoadState};

/// 单条历史头像。
#[derive(Clone)]
struct Entry {
    /// `chatPhoto.id`（`profilePhoto` 形态为 `profilePhoto.id`；没有时为 0）。
    photo_id: i64,
    /// `chatPhoto.added_date`（Unix 秒；当前头像占位条目为 0）。
    added_date: i32,
    full: AvatarPhoto,
}

impl Entry {
    fn matches(&self, photo_id: i64, file_id: i32) -> bool {
        (photo_id != 0 && self.photo_id == photo_id)
            || (file_id > 0 && self.full.file_id == file_id)
    }
}

fn entry_from_photo(photo: &AvatarPhoto) -> Entry {
    Entry {
        photo_id: photo.id,
        added_date: 0,
        full: photo.clone(),
    }
}

fn same_as_entry(entry: &Entry, photo: &AvatarPhoto) -> bool {
    entry.matches(photo.id, photo.file_id)
}

/// 优先用历史里那张已带本地路径 / added_date 的条目，同时补上 full info 里的动态头像句柄。
fn preferred_entry(photo: &AvatarPhoto, history: &[Entry]) -> Entry {
    match history.iter().find(|entry| same_as_entry(entry, photo)) {
        Some(entry) => {
            let mut entry = entry.clone();
            if entry.full.animation.is_none() {
                entry.full.animation = photo.animation.clone();
            }
            entry.full.has_animation |= photo.has_animation;
            if entry.full.local_path.is_none() {
                entry.full.local_path = photo.local_path.clone();
            }
            entry
        }
        None => entry_from_photo(photo),
    }
}

fn parse_history(update: &Value) -> Vec<Entry> {
    let Some(list) = update.get("photos").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out: Vec<Entry> = Vec::new();
    for raw in list {
        let photo_id = raw.get("id").and_then(Value::as_i64).unwrap_or(0);
        let added_date = raw.get("added_date").and_then(Value::as_i64).unwrap_or(0) as i32;
        // 查看器按长边 1280 档解码；没有更大的档位时 from_profile_photo 会回退到最大档。
        let Some(full) = AvatarPhoto::from_profile_photo(raw, 1280) else {
            continue;
        };
        if full.file_id <= 0 && full.local_path.is_none() {
            continue;
        }
        if photo_id != 0 && out.iter().any(|entry| entry.photo_id == photo_id) {
            continue;
        }
        out.push(Entry {
            photo_id,
            added_date,
            full,
        });
    }
    out
}

/// `userFullInfo` 里与头像查看顺序有关的两张照片。
#[derive(Clone, Default)]
struct FullPhotos {
    /// 自己为联系人单独设置的个人头像：不在 `getUserProfilePhotos` 列表里，必须单独排第一张。
    personal: Option<AvatarPhoto>,
    /// 用户的公开主头像：用来判断资料页当前头像是不是主头像（是则用历史里的高清档替换低清副本）。
    main: Option<AvatarPhoto>,
}

/// 按「个人头像 → 主头像 → 其余历史」的顺序生成查看列表。
///
/// `getUserProfilePhotos` 按添加时间倒序返回，当前主头像可能排在列表中间；点开查看器
/// 第一张必须是资料页上正在显示的那张头像，所以先用 full info 里的主头像 / 个人头像打头，
/// 再从历史列表里排除同一张（按 file id 认），其余按服务端顺序接在后面。
/// 没有 full info 时退回资料页当前头像打头，保证不会先显示别人的照片。
fn build_entries(
    history: &[Entry],
    current: Option<&AvatarPhoto>,
    full: Option<&FullPhotos>,
) -> (Vec<Entry>, usize) {
    let personal = full.and_then(|info| info.personal.as_ref());
    let main = full.and_then(|info| info.main.as_ref());
    let first = personal.or(main).or(current);
    let Some(first) = first else {
        return (history.to_vec(), 0);
    };
    // 历史里同一张头像有高清档和 added_date，优先拿它当首项。
    let mut entries = vec![preferred_entry(first, history)];
    if personal.is_some() {
        if let Some(main) = main {
            if !entries.iter().any(|entry| same_as_entry(entry, main)) {
                entries.push(preferred_entry(main, history));
            }
        }
    }
    for entry in history {
        if entries
            .iter()
            .any(|existing| same_as_entry(entry, &existing.full))
        {
            continue;
        }
        entries.push(entry.clone());
    }
    (entries, 0)
}

/// 把 Unix 秒格式化成 `YYYY/M/D HH:MM`（东八区，与消息时间口径一致）。
fn format_photo_date(timestamp: i32) -> String {
    if timestamp <= 0 {
        return String::new();
    }
    let secs = i64::from(timestamp) + 8 * 3600;
    let days = secs.div_euclid(86_400);
    let day_secs = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year}/{month}/{day} {:02}:{:02}",
        day_secs / 3600,
        (day_secs % 3600) / 60
    )
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// demo 构建的头像历史样例（仅用于界面样式截图；真实构建不编译）。
#[cfg(feature = "demo")]
fn demo_history() -> Vec<Entry> {
    let paths = [
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/app/icon-512.png"),
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("run-data-demo/demo-media/photo-grid.png"),
    ];
    let base = 1_767_225_600_i32;
    (0..5)
        .map(|i| {
            let photo = AvatarPhoto {
                id: 9000 + i,
                local_path: Some(paths[i as usize % paths.len()].clone()),
                ..AvatarPhoto::default()
            };
            Entry {
                photo_id: photo.id,
                added_date: base - (i as i32) * 30 * 86_400,
                full: photo.clone(),
            }
        })
        .collect()
}

/// 资料页头像查看器的全部状态。
#[derive(Default)]
pub(crate) struct AvatarViewer {
    open: bool,
    /// 当前查看的是哪个用户（群 / 频道为 chat id）；用于把异步回包对号入座。
    owner_id: i64,
    /// 用户 / 机器人 / 自己的资料页：有历史头像可拉；群 / 频道只有当前头像。
    user_owner: bool,
    title: String,
    entries: Vec<Entry>,
    index: usize,
    /// 打开时资料页上的主头像：历史回包到达后用它决定默认选中项。
    current_photo: Option<AvatarPhoto>,
    /// 按用户 id 缓存的原始历史列表（不含当前主头像的补位）。
    cache: HashMap<i64, Vec<Entry>>,
    /// 按用户 id 缓存的 `userFullInfo` 头像（个人头像 / 主头像）。
    full: HashMap<i64, FullPhotos>,
    ui: AvatarViewerUi,
}

impl AvatarViewer {
    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    pub(crate) fn is_fullscreen(&self) -> bool {
        self.open && self.ui.fullscreen
    }

    /// 打开资料页头像查看器。返回需要补拉历史头像的用户 id（群 / 频道 / 没有用户 id 时为 None）。
    pub(crate) fn open_profile(
        &mut self,
        ctx: &egui::Context,
        data: &ProfileData,
        self_user_id: Option<i64>,
    ) -> Option<i64> {
        let kind = data.kind;
        let id = data.id;
        let chat_id = data.chat_id;
        let title = data.title.clone();
        let photo = data.photo.clone();
        let user_owner = !matches!(kind, ProfileKind::Channel | ProfileKind::Group);
        let owner_id = if user_owner {
            if kind == ProfileKind::Own {
                self_user_id.unwrap_or(id)
            } else {
                id
            }
        } else {
            chat_id.unwrap_or(id)
        };
        let history = if user_owner && owner_id != 0 {
            self.cache.get(&owner_id).map(Vec::as_slice).unwrap_or(&[])
        } else {
            &[]
        };
        let (entries, index) = build_entries(history, photo.as_ref(), self.full.get(&owner_id));
        if std::env::var_os("TD_TRACE").is_some() {
            let current = photo.as_ref();
            eprintln!(
                "[avatar-history] open owner={owner_id} user_owner={user_owner} current=[{}] cached={} merged={} index={index}",
                current
                    .map(|photo| format!(
                        "id={} file={} mini={} local={}",
                        photo.id,
                        photo.file_id,
                        photo.mini.as_ref().map(Vec::len).unwrap_or(0),
                        photo.local_path.is_some()
                    ))
                    .unwrap_or_else(|| "none".to_owned()),
                history.len(),
                entries.len()
            );
        }
        #[cfg(feature = "demo")]
        let (entries, index) = if entries.len() <= 1 && user_owner {
            (demo_history(), 0)
        } else {
            (entries, index)
        };
        if entries.is_empty() {
            return None;
        }
        self.open = true;
        self.owner_id = owner_id;
        self.user_owner = user_owner;
        self.title = title;
        self.entries = entries;
        self.index = index;
        self.current_photo = photo;
        self.ui.open();
        ctx.request_repaint();
        (user_owner && owner_id != 0).then_some(owner_id)
    }

    /// `getUserProfilePhotos` 的异步回包（`@extra` 以 `avatar_history:` 开头）。
    pub(crate) fn on_profile_photos(&mut self, extra: &str, update: &Value) {
        let Some(owner) = extra
            .strip_prefix("avatar_history:")
            .and_then(|value| value.parse::<i64>().ok())
        else {
            return;
        };
        let history = parse_history(update);
        if std::env::var_os("TD_TRACE").is_some() {
            eprintln!(
                "[avatar-history] response owner={owner} entries={} [{}]",
                history.len(),
                history
                    .iter()
                    .map(|entry| format!(
                        "id={} file={} date={} mini={} local={}",
                        entry.photo_id,
                        entry.full.file_id,
                        entry.added_date,
                        entry.full.mini.as_ref().map(Vec::len).unwrap_or(0),
                        entry.full.local_path.is_some()
                    ))
                    .collect::<Vec<_>>()
                    .join("; ")
            );
        }
        self.cache.insert(owner, history.clone());
        if !(self.open && self.user_owner && self.owner_id == owner) {
            return;
        }
        // 回包到达前用户可能已经切到某一张：按 id 保留选中项；否则回到当前主头像。
        let previous = self
            .entries
            .get(self.index)
            .map(|entry| (entry.photo_id, entry.full.file_id));
        let (entries, default_index) =
            build_entries(&history, self.current_photo.as_ref(), self.full.get(&owner));
        if entries.is_empty() {
            return;
        }
        let index = previous
            .and_then(|(photo_id, file_id)| {
                entries
                    .iter()
                    .position(|entry| entry.matches(photo_id, file_id))
            })
            .unwrap_or(default_index);
        self.entries = entries;
        self.index = index.min(self.entries.len().saturating_sub(1));
    }

    /// `getUserFullInfo` / `updateUserFullInfo` 里的头像字段：记下个人头像与主头像，
    /// 供查看器把「当前显示的个人头像」排在第一张、并用历史里的高清档替换低清副本。
    pub(crate) fn on_user_full_info(&mut self, user_id: i64, full: &Value) {
        let parse = |key: &str| {
            full.get(key)
                .filter(|value| !value.is_null())
                .and_then(|value| AvatarPhoto::from_profile_photo(value, 1280))
        };
        let info = FullPhotos {
            personal: parse("personal_photo"),
            main: parse("photo"),
        };
        if std::env::var_os("TD_TRACE").is_some() {
            eprintln!(
                "[avatar-history] full user={user_id} personal={:?} main={:?}",
                info.personal
                    .as_ref()
                    .map(|photo| (photo.id, photo.file_id)),
                info.main.as_ref().map(|photo| (photo.id, photo.file_id))
            );
        }
        self.full.insert(user_id, info);
        if !(self.open && self.user_owner && self.owner_id == user_id) {
            return;
        }
        let previous = self
            .entries
            .get(self.index)
            .map(|entry| (entry.photo_id, entry.full.file_id));
        let history = self.cache.get(&user_id).map(Vec::as_slice).unwrap_or(&[]);
        let (entries, default_index) = build_entries(
            history,
            self.current_photo.as_ref(),
            self.full.get(&user_id),
        );
        if entries.is_empty() {
            return;
        }
        let index = previous
            .filter(|_| self.index > 0)
            .and_then(|(photo_id, file_id)| {
                entries
                    .iter()
                    .position(|entry| entry.matches(photo_id, file_id))
            })
            .unwrap_or(default_index);
        self.entries = entries;
        self.index = index.min(self.entries.len().saturating_sub(1));
    }

    pub(crate) fn close(&mut self, ctx: &egui::Context) {
        if self.ui.fullscreen {
            super::media::set_viewer_fullscreen(ctx, false);
        }
        self.open = false;
        self.entries.clear();
        self.index = 0;
        self.current_photo = None;
        self.ui = AvatarViewerUi::default();
    }

    /// 切换账户 / 重建客户端时清空全部缓存与在看的头像。
    pub(crate) fn reset(&mut self) {
        self.cache.clear();
        self.full.clear();
        self.open = false;
        self.entries.clear();
        self.index = 0;
        self.current_photo = None;
        self.title.clear();
        self.owner_id = 0;
        self.user_owner = false;
        self.ui = AvatarViewerUi::default();
    }

    /// 每帧绘制查看器并处理动作；返回是否仍需继续要帧。
    pub(crate) fn tick(
        &mut self,
        ui: &mut Ui,
        loading_style: crate::settings::LoadingStyle,
    ) -> bool {
        if !self.open {
            return false;
        }
        let ctx = ui.ctx().clone();
        crate::ui::pages::message::playback::set(&ctx, None);
        if self.entries.is_empty() {
            self.close(&ctx);
            return false;
        }
        if self.index >= self.entries.len() {
            self.index = self.entries.len().saturating_sub(1);
        }
        let total = self.entries.len();
        let index = self.index;
        let current = media_cache::viewer_texture_best(
            &ctx,
            &[&self.entries[index].full],
            self.entries[index].full.file_id,
            Priority::High,
        );
        // 预取相邻两张：滚轮 / 方向键切换时可以直接出图。
        if index > 0 {
            let previous = &self.entries[index - 1];
            let _ = media_cache::viewer_texture_best(
                &ctx,
                &[&previous.full],
                previous.full.file_id,
                Priority::Low,
            );
        }
        if index + 1 < total {
            let next = &self.entries[index + 1];
            let _ = media_cache::viewer_texture_best(
                &ctx,
                &[&next.full],
                next.full.file_id,
                Priority::Low,
            );
        }
        if current.state == LoadState::Pending {
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
        }
        let error = (current.state == LoadState::Failed)
            .then(|| crate::i18n::tr_owned("own.common.failed_to_load_image"));
        let date = format_photo_date(self.entries[index].added_date);
        let photo = &self.entries[index].full;
        let animated = photo.animation.is_some();
        let view = AvatarViewData {
            title: &self.title,
            date: &date,
            index,
            total,
            texture: current.texture.as_ref(),
            photo: Some(photo),
            animated,
            error: error.as_deref(),
            loading_style,
        };
        let actions = crate::ui::overlays::avatar_viewer::show(ui, &view, &mut self.ui);
        let mut busy = self.ui.is_animating();
        for action in actions {
            match action {
                AvatarViewerAction::Close => {
                    self.close(&ctx);
                    return false;
                }
                AvatarViewerAction::Previous => {
                    if self.index > 0 {
                        self.index -= 1;
                        busy = true;
                    }
                }
                AvatarViewerAction::Next => {
                    if self.index + 1 < self.entries.len() {
                        self.index += 1;
                        busy = true;
                    }
                }
                AvatarViewerAction::Retry => {
                    if let Some(entry) = self.entries.get(self.index) {
                        let file_id = entry.full.file_id;
                        media_cache::invalidate(file_id, entry.full.local_path.as_deref());
                        if file_id > 0 {
                            crate::ui::components::avatars::request_download(
                                file_id,
                                Priority::High,
                            );
                        }
                        busy = true;
                    }
                }
                AvatarViewerAction::Fullscreen(fullscreen) => {
                    self.ui.fullscreen = fullscreen;
                    super::media::set_viewer_fullscreen(&ctx, fullscreen);
                }
            }
        }
        busy
    }
}

impl super::App {
    /// 资料页 hero 头像点击：打开头像查看器；用户资料页按需补拉历史头像。
    pub(crate) fn open_profile_avatar_viewer(&mut self, ctx: &egui::Context) {
        let Some(data) = self.profile_page.as_ref() else {
            return;
        };
        let self_user_id = self.self_user_id;
        let owner = self.avatar_viewer.open_profile(ctx, data, self_user_id);
        if let Some(owner) = owner {
            self.queue.push(
                format!("avatar_history:{owner}"),
                Priority::High,
                crate::tdlib::api::td_api::get_user_profile_photos(owner, 0, 100),
            );
        }
    }

    /// 资料页头像查看器一帧。
    pub(crate) fn tick_avatar_viewer(&mut self, ui: &mut Ui) -> bool {
        self.avatar_viewer.tick(ui, self.settings.loading_style)
    }
}
