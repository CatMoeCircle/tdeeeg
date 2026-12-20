//! 输入框附件（草稿）的 App 层状态与接线。
//!
//! 草稿附件列表（种类 / 尺寸 / 描述 / 封面 / 剧透）
//!   与分类校验 → 数据层已在 `crate::store::attachment`（共享契约，本文件不重复实现）。
//! 发送时的相册分批
//!   → `crate::store::attachment::batches`；真正发 TDLib 在
//!   `app/chat_actions.rs::send_composer_message`。
//!
//! 本文件只做 App 侧接线：文件选择器（rfd）、分类结果落地（含被拒绝的 toast）、
//! P0 弹窗（投票 / 清单 / 名片 / 位置）、以及发送前的权限复核（AGENTS.md V1 第二层防御）。
//! UI 绘制在 `crate::ui::pages::message::attachments`（menu.rs 曲别针菜单 / tray.rs 附件托盘）。

use std::path::PathBuf;

use super::*;
use crate::store::attachment::{self, AttachmentItem, AttachmentKind, ClassifyOutcome};
use crate::store::permissions::{Capability, SendRights};
use crate::ui::components::toast;
use crate::ui::pages::message::attachments::menu::AttachMenuAction;
use crate::ui::pages::message::attachments::tray::TrayAction;

/// 草稿附件。
///
/// 挂在 `ChatActions` 上而不是 App 顶层：账户投影（`app/accounts.rs`）按字段
/// `mem::take` 整个 `ChatActions`，切账户时自动保存 / 恢复 / 清理，不需要再改
/// accounts.rs 与 init.rs。
#[derive(Debug, Clone, Default)]
pub(crate) struct ComposerAttachments {
    pub items: Vec<AttachmentItem>,
    pub selected: Option<usize>,
    /// 每个附件各自的描述草稿（相册里可分别带描述）。
    ///
    /// 与 `items[i].caption` 是同一份数据：发送只读 `items[i].caption`，这里保存
    /// 托盘输入框的草稿文本，写入统一走 [ComposerAttachments::set_caption]。
    pub captions: Vec<String>,
}

impl ComposerAttachments {
    /// 追加一个已分类附件（路径重复时不重复添加，返回是否真的加入）。
    pub(crate) fn push(&mut self, item: AttachmentItem) -> bool {
        let caption = item.caption.clone();
        let pushed = attachment::push_unique(&mut self.items, item);
        if pushed {
            self.captions.push(caption);
        }
        pushed
    }

    /// 移除一个附件；返回是否真的移除了（越界 = UI 传了脏下标）。
    pub(crate) fn remove(&mut self, index: usize) -> bool {
        if index >= self.items.len() {
            return false;
        }
        self.items.remove(index);
        if index < self.captions.len() {
            self.captions.remove(index);
        }
        // 选中项顺延：删掉选中的清空；删掉前面的往前挪一格。
        self.selected = match self.selected {
            Some(selected) if selected == index => None,
            Some(selected) if selected > index => Some(selected - 1),
            other => other,
        };
        true
    }

    /// 写某个附件的描述（托盘输入框 → 草稿）。
    pub(crate) fn set_caption(&mut self, index: usize, caption: String) -> bool {
        let Some(item) = self.items.get_mut(index) else {
            return false;
        };
        item.caption = caption;
        if let Some(slot) = self.captions.get_mut(index) {
            *slot = item.caption.clone();
        }
        true
    }

    /// 设置 / 清除剧透（只有图片 / 视频支持）。
    pub(crate) fn set_spoiler(&mut self, index: usize, spoiler: bool) -> bool {
        let Some(item) = self.items.get_mut(index) else {
            return false;
        };
        if !item.kind.can_spoil() {
            return false;
        }
        item.spoiler = spoiler;
        true
    }

    /// 设置 / 清除自定义封面（卡片类附件：文档 / 视频 / 音频）。
    pub(crate) fn set_cover(&mut self, index: usize, cover: Option<PathBuf>) -> bool {
        let Some(item) = self.items.get_mut(index) else {
            return false;
        };
        if cover.is_some() && !item.kind.can_cover() {
            return false;
        }
        item.cover = cover;
        true
    }

    /// 清空（切会话 / 发送完成 / 进入编辑）。
    pub(crate) fn clear(&mut self) {
        self.items.clear();
        self.captions.clear();
        self.selected = None;
    }
}

/// 曲别针菜单里的三个文件入口。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AttachmentPicker {
    /// 图片 + 视频。
    Photo,
    /// 任意文件（文档发送）。
    File,
    /// 音乐。
    Music,
}

/// 图片 + 视频的扩展名。
const PHOTO_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "heic", "heif", "mp4", "mov", "mkv", "avi", "webm",
    "m4v", "mpeg", "mpg", "wmv", "flv", "3gp", "ogv",
];
/// 音乐扩展名。
const MUSIC_EXTS: &[&str] = &[
    "mp3", "m4a", "aac", "ogg", "opus", "flac", "wav", "wma", "amr",
];

/// 附件种类 → 需要的发送能力（动图按图片位）。
pub(crate) fn capability_for_attachment(kind: AttachmentKind) -> Capability {
    match kind {
        AttachmentKind::Photo | AttachmentKind::Animation => Capability::Photos,
        AttachmentKind::Video => Capability::Videos,
        AttachmentKind::Audio => Capability::Audios,
        AttachmentKind::Document => Capability::Documents,
    }
}

/// P0 弹窗能发出的四类内容（投票 / 清单 / 名片 / 位置）。
///
/// V1 第二层防御：入口可见性由 SendRights::attach() 判定，提交端再按同一套
/// Capability 复核一次，绕过 UI 的直达路由同样被拦住。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComposedContent {
    Poll,
    Checklist,
    Contact,
    Location,
}

impl ComposedContent {
    /// 该内容类型需要的发送能力（与 SendRights::attach 的判定位完全一致）。
    pub(crate) fn capability(self) -> Capability {
        match self {
            Self::Poll | Self::Checklist => Capability::Polls,
            Self::Contact | Self::Location => Capability::BasicMessages,
        }
    }

    /// 日志里的中文名字（只进日志，不进 UI 文案）。
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Poll => "投票",
            Self::Checklist => "清单",
            Self::Contact => "名片",
            Self::Location => "位置",
        }
    }
}

/// 内容发送的权限复核（纯函数，单测断言允许 / 拒绝两侧）：返回第一个不满足的能力。
///
/// 先看能不能发消息（can_send_messages），再看内容自己的能力位。
pub(crate) fn composer_denied_content_capability(
    rights: &SendRights<'_>,
    content: ComposedContent,
) -> Option<Capability> {
    if !rights.can_send_messages() {
        return Some(Capability::BasicMessages);
    }
    let capability = content.capability();
    if rights.can(capability) {
        None
    } else {
        Some(capability)
    }
}

/// 发送前的权限复核（纯函数，单测断言允许 / 拒绝两侧）。
///
/// 返回第一个不满足的能力；`None` = 全部允许。
/// 顺序：先看能不能发消息（`can_send_messages`），再逐个附件看对应能力位。
pub(crate) fn composer_denied_capability(
    rights: &SendRights<'_>,
    items: &[AttachmentItem],
) -> Option<Capability> {
    if !rights.can_send_messages() {
        return Some(Capability::BasicMessages);
    }
    items
        .iter()
        .map(|item| capability_for_attachment(item.kind))
        .find(|capability| !rights.can(*capability))
}

fn denied_text(capability: Capability) -> String {
    match capability {
        Capability::BasicMessages => {
            crate::i18n::tr("GlobalSendMessageRestricted", "此群组不允许发送消息。")
        }
        _ => crate::i18n::tr("GlobalAttachMediaRestricted", "此群组不允许发送媒体。"),
    }
}

/// 展示用的文件名（取不到时退回完整路径，避免空文案）。
fn file_label(path: &std::path::Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

impl App {
    /// 当前账户是否 Telegram Premium（`updateUser.is_premium`）。
    pub(crate) fn composer_premium(&self) -> bool {
        self.self_user_id
            .and_then(|id| self.users.get(&id))
            .map(|user| user.is_premium)
            .unwrap_or(false)
    }

    /// 群 / 频道的成员身份是否已经从 TDLib 拿到（发送前复核的前置条件）。
    fn composer_membership_known(&self, chat: &crate::store::models::ChatItem) -> bool {
        if let Some(id) = chat.supergroup_id {
            return self.membership.supergroup(id).is_some();
        }
        if let Some(id) = chat.basic_group_id {
            return self.membership.basic_group(id).is_some();
        }
        // 私聊 / 收藏 / 机器人 / 密聊：没有成员身份这回事。
        true
    }

    /// 当前会话的发送权限上下文（AGENTS.md V1：单一判定函数，菜单与发送路径共用）。
    ///
    /// `premium_available` 暂用 `true`：本客户端还没接 Premium 购买入口，
    /// 购买引导**未验证**；按「未知放开」保留入口（点了会 toast 提示订阅），
    /// 不误伤已订阅用户。
    pub(crate) fn composer_send_rights(&self, chat_id: i64) -> Option<SendRights<'_>> {
        let chat = self.chat_by_id(chat_id)?;
        let peer_is_bot = chat.kind == crate::store::models::ChatKind::Bot
            || chat
                .user_id
                .and_then(|id| self.users.get(&id))
                .map(|user| user.is_bot)
                .unwrap_or(false);
        Some(SendRights {
            chat,
            membership: &self.membership,
            self_user_id: self.self_user_id,
            peer_is_bot,
            premium: self.composer_premium(),
            premium_available: true,
            editing: self.chat_actions.composer.editing.is_some(),
        })
    }

    /// 这个会话能不能作为转发 / 分享目标（V1 单一判定的 App 入口）。
    ///
    /// 转发选择器和提交端共用：`SendRights::can_forward_to` 在基本发言位之外，
    /// 还排除只读频道 / 广播群、离群封禁、个人限制、屏蔽私聊等 `bar_state` 阻断态。
    pub(crate) fn can_forward_to_chat(&self, chat_id: i64) -> bool {
        self.composer_send_rights(chat_id)
            .is_some_and(|rights| rights.can_forward_to())
    }

    /// 追加文件（逐个 classify；被拒绝的 toast 提示；GIF 追加后提示「GIF 将以动图方式发送」）。
    ///
    /// `force_document = true`（曲别针菜单的「文件」）跳过图片 / 视频 / 音频识别，
    /// 一律按文档发送（`classifyAttachment(path, true)`）。
    pub(crate) fn composer_add_files(&mut self, paths: Vec<PathBuf>, force_document: bool) {
        if paths.is_empty() {
            return;
        }
        let premium = self.composer_premium();
        let mut added = 0usize;
        let mut gif_added = false;
        for path in paths {
            // 相册约束随列表变化：列表里已经有可组相册的附件时，超尺寸图片直接拒绝
            let album = attachment::in_album(&self.chat_actions.composer_attachments.items);
            match attachment::classify(&path, force_document, album, premium) {
                ClassifyOutcome::Ok(item) => {
                    let kind = item.kind;
                    if self.chat_actions.composer_attachments.push(item) {
                        added += 1;
                        gif_added |= kind == AttachmentKind::Animation;
                    } else {
                        // 重复文件：列表里已经有一模一样的一份，不重复添加（托盘本身是可见结果）。
                        eprintln!("[attach] 跳过重复文件：{}", file_label(&path));
                    }
                }
                ClassifyOutcome::Rejected(reason) => {
                    let name = file_label(&path);
                    eprintln!("[attach] 拒绝 {name}：{reason:?}");
                    toast::error(format!("{name}：{}", reason.text()));
                }
            }
        }
        if gif_added {
            toast::info(crate::i18n::web(
                "attachment.gifAsAnimation",
                "GIF 将以动图方式发送",
            ));
        }
        eprintln!(
            "[attach] 追加 {added} 个附件（force_document={force_document}，共 {} 个）",
            self.chat_actions.composer_attachments.items.len()
        );
    }

    /// 移除第 index 个附件（托盘 / 旧接口共用）。
    pub(crate) fn composer_remove_attachment(&mut self, index: usize) {
        if self.chat_actions.composer_attachments.remove(index) {
            eprintln!(
                "[attach] 移除附件 {index}（剩余 {} 个）",
                self.chat_actions.composer_attachments.items.len()
            );
        } else {
            eprintln!(
                "[attach] 移除附件失败：下标 {index} 越界（共 {} 项）",
                self.chat_actions.composer_attachments.items.len()
            );
        }
    }

    /// 调试入口：`TD_COMPOSER_ATTACH=路径1;路径2` 首次打开会话后导入附件（只导一次）。
    ///
    /// 为什么放在这里而不是 `apply_debug_env`：切会话会清空草稿附件
    /// （`p0_reset_for_chat` → `ComposerState::default()`），启动早期导入的附件会被第一次
    /// 打开会话冲掉。放在清理之后 + 进程内只导一次，既能截图又能避免每次切会话都重放。
    pub(crate) fn seed_debug_composer_attachments(&mut self) {
        use std::sync::atomic::{AtomicBool, Ordering};
        static SEEDED: AtomicBool = AtomicBool::new(false);
        let Some(raw) = std::env::var_os("TD_COMPOSER_ATTACH") else {
            return;
        };
        if SEEDED.swap(true, Ordering::Relaxed) {
            return;
        }
        let paths: Vec<std::path::PathBuf> = raw
            .to_string_lossy()
            .split(';')
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(std::path::PathBuf::from)
            .collect();
        if paths.is_empty() {
            return;
        }
        eprintln!("[composer-attach] 调试导入 {} 个附件", paths.len());
        self.composer_add_files(paths, false);
    }

    /// 清空草稿附件（切会话 / 发送成功 / 进入编辑）。
    pub(crate) fn composer_clear_attachments(&mut self) {
        self.chat_actions.composer_attachments.clear();
    }

    /// 打开文件选择器（多选），选完按 [AttachmentPicker] 的分类追加。
    pub(crate) fn composer_pick_files(&mut self, picker: AttachmentPicker) {
        let title = match picker {
            AttachmentPicker::Photo => {
                crate::i18n::web("chat.choosePhotoOrVideo", "选择图片或视频")
            }
            AttachmentPicker::File => crate::i18n::web("attachment.chooseFile", "选择文件"),
            AttachmentPicker::Music => crate::i18n::web("attachment.chooseMusic", "选择音乐"),
        };
        let mut dialog = crate::filedlg::FileDialog::new().set_title(title);
        dialog = match picker {
            AttachmentPicker::Photo => dialog.add_filter(
                crate::i18n::web("chat.photosAndVideos", "图片和视频"),
                PHOTO_EXTS,
            ),
            AttachmentPicker::Music => dialog.add_filter(
                crate::i18n::web("attachment.chooseMusic", "选择音乐"),
                MUSIC_EXTS,
            ),
            // 「文件」不设过滤（File 入口同样任意文件）。
            AttachmentPicker::File => dialog,
        };
        let Some(paths) = dialog.pick_files() else {
            // 用户取消：没有动作发生，不需要 toast（V3 针对"点了却什么都不发生"）。
            return;
        };
        self.composer_add_files(paths, picker == AttachmentPicker::File);
    }

    /// 投票弹窗的媒体选择：打开系统对话框，把选中的文件转成 [`PollMedia`] 交给弹窗。
    ///
    /// 图片 / 视频用 `image` 探测尺寸（视频探测不到就当 0，TDLib 会自己补）；音乐只需要
    /// 时长，拿不到同样给 0。取消选择不发 toast（与附件选择器一致）。
    pub(crate) fn poll_pick_media(
        &mut self,
        target: crate::data::poll_media::PollMediaTarget,
        kind: crate::ui::overlays::p0::PollMediaPick,
    ) {
        use crate::data::poll_media::PollMedia;
        use crate::ui::overlays::p0::PollMediaPick;

        let (title, filter, exts) = match kind {
            PollMediaPick::Gallery => (
                crate::i18n::web("chat.choosePhotoOrVideo", "选择图片或视频"),
                crate::i18n::web("chat.photosAndVideos", "图片和视频"),
                PHOTO_EXTS,
            ),
            PollMediaPick::Audio => (
                crate::i18n::web("attachment.chooseMusic", "选择音乐"),
                crate::i18n::web("attachment.chooseMusic", "选择音乐"),
                MUSIC_EXTS,
            ),
        };
        let Some(path) = crate::filedlg::FileDialog::new()
            .set_title(title)
            .add_filter(filter, exts)
            .pick_file()
        else {
            return;
        };
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let ext = name.rsplit('.').next().unwrap_or_default().to_string();
        let media = match kind {
            PollMediaPick::Audio => PollMedia::Audio {
                path: path.clone(),
                duration: 0,
            },
            PollMediaPick::Gallery => {
                let (width, height) = image::image_dimensions(&path)
                    .map(|(width, height)| (width as i32, height as i32))
                    .unwrap_or((0, 0));
                // 视频扩展名走视频分支（尺寸探测不到就留 0，TDLib 自己补）。
                if crate::store::attachment::is_video_extension(&ext) {
                    PollMedia::Video {
                        path: path.clone(),
                        width,
                        height,
                        duration: 0,
                    }
                } else {
                    PollMedia::Photo {
                        path: path.clone(),
                        width,
                        height,
                    }
                }
            }
        };
        if let Err(error) = crate::data::poll_media::check_target(target, &media) {
            // 组合不合法（例如给简介挂链接）：说清楚原因，不静默吞掉（V3）。
            crate::ui::components::toast::error(error);
            return;
        }
        self.p0_ui.pending_poll_media = Some((target, media));
    }

    /// 发送前的权限复核（AGENTS.md V1 第二层防御）。
    ///
    /// 不合法：toast 拒绝 + 日志，返回 false（调用方必须立刻 return，不能静默继续发送）。
    pub(crate) fn composer_check_send_allowed(
        &self,
        chat_id: i64,
        items: &[AttachmentItem],
    ) -> bool {
        let Some(rights) = self.composer_send_rights(chat_id) else {
            // 会话已经不在 store 里：不在这里拦（发送本身会由 TDLib 报错并 toast）。
            eprintln!("[send] 权限复核跳过：chat {chat_id} 不在 store 里");
            return true;
        };
        // 成员身份还没回来（getSupergroup / getBasicGroup 未回）：群 / 频道的 chat.permissions
        // 只是「普通成员的默认值」（频道里 can_send_basic_messages 恒为 false，管理员照样能发），
        // 在这一窗口里拒绝会误伤管理员。与契约的「未知放开」一致，交给 TDLib 判。
        if !self.composer_membership_known(rights.chat) {
            eprintln!("[send] 权限复核跳过：chat {chat_id} 的成员身份还没拿到");
            return true;
        }
        let Some(capability) = composer_denied_capability(&rights, items) else {
            return true;
        };
        let text = denied_text(capability);
        eprintln!(
            "[send] 权限拒绝：chat {chat_id} 缺少 {capability:?}（附件 {} 个）",
            items.len()
        );
        toast::warning(text);
        false
    }

    /// P0 内容（投票 / 清单 / 名片 / 位置）的提交端权限复核（AGENTS.md V1 第二层防御）。
    ///
    /// 与 App::composer_check_send_allowed 同一套语义：会话不在 store / 成员身份未知时
    /// 按「未知放开」交给 TDLib 判；明确禁止时 toast 并返回 false，调用方必须保留弹窗。
    pub(crate) fn composer_check_content_allowed(
        &self,
        chat_id: i64,
        content: ComposedContent,
    ) -> bool {
        let Some(rights) = self.composer_send_rights(chat_id) else {
            eprintln!(
                "[send] 权限复核跳过：chat {chat_id} 不在 store 里（{}）",
                content.label()
            );
            return true;
        };
        if !self.composer_membership_known(rights.chat) {
            eprintln!(
                "[send] 权限复核跳过：chat {chat_id} 的成员身份还没拿到（{}）",
                content.label()
            );
            return true;
        }
        let Some(capability) = composer_denied_content_capability(&rights, content) else {
            return true;
        };
        eprintln!(
            "[send] 权限拒绝：chat {chat_id} 不允许发送{}（缺少 {capability:?}）",
            content.label()
        );
        toast::warning(denied_text(capability));
        false
    }
}

impl App {
    /// P0 发送弹窗（投票 / 清单 / 名片 / 位置）的目标会话。
    ///
    /// 没有打开会话时 toast 拒绝、不打开弹窗：打开一个注定发不出去的弹窗，
    /// 提交时再静默失败正是 V3 要禁止的「点了没反应」。
    fn composer_p0_target_chat(&self) -> Option<i64> {
        match self.selected_chat {
            Some(chat_id) if chat_id != 0 => Some(chat_id),
            _ => {
                eprintln!("[attach] 没有打开会话，P0 发送弹窗不打开");
                toast::warning(crate::i18n::tr("SelectChat", "请先选择会话"));
                None
            }
        }
    }

    /// 附件菜单动作 → 打开文件选择器 / 打开 P0 弹窗（投票、清单、名片、位置）。
    ///
    /// 选项可见性由 `SendRights::attach()` 决定（UI 只在为真时渲染），这里是"点了之后"的执行端。
    pub(crate) fn composer_attach_action(&mut self, action: AttachMenuAction) {
        // 选中任意一项后菜单收起；再点曲别针重新展开。
        self.chat_actions.composer.attach_menu_open = false;
        match action {
            AttachMenuAction::Photo => self.composer_pick_files(AttachmentPicker::Photo),
            AttachMenuAction::File => self.composer_pick_files(AttachmentPicker::File),
            AttachMenuAction::Music => self.composer_pick_files(AttachmentPicker::Music),
            // 四个 P0 弹窗在打开时绑定目标会话：切会话后草稿仍然发回这里（不会漂移）。
            AttachMenuAction::Checklist => {
                if let Some(chat_id) = self.composer_p0_target_chat() {
                    self.p0_ui.open_checklist(chat_id)
                }
            }
            AttachMenuAction::Poll => {
                if let Some(chat_id) = self.composer_p0_target_chat() {
                    self.p0_ui.open_poll(chat_id)
                }
            }
            AttachMenuAction::Contact => {
                if let Some(chat_id) = self.composer_p0_target_chat() {
                    self.p0_ui.open_contact(chat_id)
                }
            }
            AttachMenuAction::Location => {
                if let Some(chat_id) = self.composer_p0_target_chat() {
                    self.p0_ui.open_location(chat_id)
                }
            }
            AttachMenuAction::PremiumRequired => toast::warning(crate::i18n::web(
                "attachment.todoNeedsPremium",
                "发送清单需要 Telegram Premium",
            )),
        }
    }

    /// 附件托盘动作 → 修改草稿状态（选中 / 描述 / 剧透 / 封面 / 移除）。
    pub(crate) fn composer_handle_tray_action(&mut self, action: TrayAction) {
        match action {
            TrayAction::Remove(index) => self.composer_remove_attachment(index),
            TrayAction::Select(index) => {
                self.chat_actions.composer_attachments.selected = Some(index);
            }
            TrayAction::SetCaption { index, caption } => {
                if !self
                    .chat_actions
                    .composer_attachments
                    .set_caption(index, caption)
                {
                    eprintln!("[attach] 设置描述失败：下标 {index} 越界");
                }
            }
            TrayAction::SetSpoiler { index, spoiler } => {
                if !self
                    .chat_actions
                    .composer_attachments
                    .set_spoiler(index, spoiler)
                {
                    eprintln!("[attach] 剧透只支持图片 / 视频：下标 {index}");
                }
            }
            TrayAction::ClearCover(index) => {
                if !self
                    .chat_actions
                    .composer_attachments
                    .set_cover(index, None)
                {
                    eprintln!("[attach] 清除封面失败：下标 {index} 越界");
                }
            }
            TrayAction::PickCover(index) => self.composer_pick_cover(index),
        }
    }

    /// 托盘的「添加封面」：选一张本地图片当视频 / 文档 / 音频的封面。
    fn composer_pick_cover(&mut self, index: usize) {
        let Some(kind) = self
            .chat_actions
            .composer_attachments
            .items
            .get(index)
            .map(|item| item.kind)
        else {
            eprintln!("[attach] 设置封面失败：下标 {index} 越界");
            return;
        };
        if !kind.can_cover() {
            eprintln!("[attach] 该附件不支持封面：{}", kind.as_str());
            return;
        }
        let Some(path) = crate::filedlg::FileDialog::new()
            .set_title(crate::i18n::web("attachment.chooseCover", "选择封面图片"))
            .add_filter(
                crate::i18n::web("chat.photosAndVideos", "图片和视频"),
                PHOTO_EXTS,
            )
            .pick_file()
        else {
            return;
        };
        if !self
            .chat_actions
            .composer_attachments
            .set_cover(index, Some(path))
        {
            eprintln!("[attach] 设置封面失败：下标 {index} 越界");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::membership::MembershipStore;
    use crate::store::models::{ChatItem, ChatKind};
    use crate::store::permissions::ChatPermissions;
    use serde_json::{json, Value};

    fn item(kind: AttachmentKind) -> AttachmentItem {
        AttachmentItem {
            path: PathBuf::from(format!("a.{}", kind.as_str())),
            name: format!("a.{}", kind.as_str()),
            kind,
            ..AttachmentItem::default()
        }
    }

    /// 「普通成员什么都发不了」的权限：验证拒绝侧。
    fn readonly() -> ChatPermissions {
        ChatPermissions {
            can_send_basic_messages: Some(true),
            can_send_photos: Some(false),
            can_send_videos: Some(false),
            can_send_documents: Some(false),
            can_send_audios: Some(false),
            can_send_polls: Some(false),
            can_send_other_messages: Some(false),
            can_react_to_messages: Some(false),
        }
    }

    /// 「普通成员可以发图片 + 视频」的权限：验证允许侧。
    fn writer() -> ChatPermissions {
        ChatPermissions {
            can_send_basic_messages: Some(true),
            can_send_photos: Some(true),
            can_send_videos: Some(true),
            can_send_documents: Some(false),
            can_send_audios: Some(false),
            can_send_polls: Some(false),
            can_send_other_messages: Some(false),
            can_react_to_messages: Some(false),
        }
    }

    fn group_chat(status: Value, permissions: ChatPermissions) -> (ChatItem, MembershipStore) {
        let mut store = MembershipStore::default();
        store.apply_supergroup(&json!({
            "id": 3,
            "status": status,
            "is_channel": false,
            "member_count": 12,
        }));
        let mut chat = ChatItem {
            id: 7,
            kind: ChatKind::Group,
            ..ChatItem::default()
        };
        chat.supergroup_id = Some(3);
        chat.permissions = permissions;
        (chat, store)
    }

    fn rights<'a>(chat: &'a ChatItem, store: &'a MembershipStore) -> SendRights<'a> {
        SendRights {
            chat,
            membership: store,
            self_user_id: Some(1),
            peer_is_bot: false,
            premium: true,
            premium_available: true,
            editing: false,
        }
    }

    /// 允许侧：普通成员有 photo + video 权限时，图片 / 视频 / 动图都不拦。
    #[test]
    fn allowed_side_grants_media() {
        let (chat, store) = group_chat(json!({ "@type": "chatMemberStatusMember" }), writer());
        let right = rights(&chat, &store);
        let items = vec![
            item(AttachmentKind::Photo),
            item(AttachmentKind::Video),
            item(AttachmentKind::Animation),
        ];
        assert_eq!(composer_denied_capability(&right, &items), None);
        assert!(right.can_send_messages());
    }

    /// 拒绝侧：群级只允许文字时，发图片被拦住（返回缺的能力，调用方 toast 拒绝）。
    #[test]
    fn denied_side_blocks_media() {
        let (chat, store) = group_chat(json!({ "@type": "chatMemberStatusMember" }), readonly());
        let right = rights(&chat, &store);
        assert_eq!(
            composer_denied_capability(&right, &[item(AttachmentKind::Photo)]),
            Some(Capability::Photos)
        );
        assert_eq!(
            composer_denied_capability(&right, &[item(AttachmentKind::Document)]),
            Some(Capability::Documents)
        );
        // 动图按图片位判定。
        assert_eq!(
            composer_denied_capability(&right, &[item(AttachmentKind::Animation)]),
            Some(Capability::Photos)
        );
    }

    /// 拒绝侧：连基本消息都不允许（禁言）时，附件一律拒绝。
    #[test]
    fn denied_side_blocks_everything_when_muted() {
        let mut permissions = writer();
        permissions.can_send_basic_messages = Some(false);
        let (chat, store) = group_chat(json!({ "@type": "chatMemberStatusMember" }), permissions);
        let right = rights(&chat, &store);
        assert!(!right.can_send_messages());
        assert_eq!(
            composer_denied_capability(&right, &[item(AttachmentKind::Photo)]),
            Some(Capability::BasicMessages)
        );
        // 纯文字也拒绝（items 为空只走 can_send_messages）。
        assert_eq!(
            composer_denied_capability(&right, &[]),
            Some(Capability::BasicMessages)
        );
    }

    /// 允许侧：私聊不看权限位（V1 "未知放开"），禁言状态也不会拦附件。
    #[test]
    fn private_chat_is_always_allowed() {
        let store = MembershipStore::default();
        let mut chat = ChatItem {
            id: 9,
            kind: ChatKind::Private,
            ..ChatItem::default()
        };
        chat.permissions = readonly();
        let right = rights(&chat, &store);
        assert_eq!(
            composer_denied_capability(&right, &[item(AttachmentKind::Photo)]),
            None
        );
    }

    /// 附件的描述 / 剧透 / 封面 / 移除：草稿状态两边（items / captions）保持一致。
    #[test]
    fn draft_state_stays_in_sync() {
        let mut attachments = ComposerAttachments::default();
        assert!(attachments.push(item(AttachmentKind::Photo)));
        assert!(
            !attachments.push(item(AttachmentKind::Photo)),
            "重复路径不重复追加"
        );
        assert_eq!(attachments.captions, vec![String::new()]);
        assert!(attachments.set_caption(0, "描述".to_string()));
        assert_eq!(attachments.items[0].caption, "描述");
        assert_eq!(attachments.captions, vec!["描述".to_string()]);
        assert!(attachments.set_spoiler(0, true));
        assert!(attachments.items[0].spoiler);
        // 文档不支持剧透 / 封面由 can_spoil / can_cover 决定。
        attachments.push(item(AttachmentKind::Document));
        assert!(!attachments.set_spoiler(1, true));
        assert!(attachments.set_cover(1, Some(PathBuf::from("cover.png"))));
        assert_eq!(attachments.items[1].cover, Some(PathBuf::from("cover.png")));
        attachments.selected = Some(1);
        assert!(attachments.remove(0));
        assert_eq!(attachments.items.len(), 1);
        assert_eq!(attachments.captions.len(), 1);
        assert_eq!(attachments.selected, Some(0), "删前面的项时选中项顺延");
        assert!(!attachments.remove(9), "越界下标返回 false，不 panic");
        attachments.clear();
        assert!(attachments.items.is_empty() && attachments.captions.is_empty());
        assert_eq!(attachments.selected, None);
    }

    /// 允许侧：有 Polls + BasicMessages 权限时，四类 P0 内容都能发。
    #[test]
    fn composed_content_allowed_side() {
        let mut permissions = writer();
        permissions.can_send_polls = Some(true);
        let (chat, store) = group_chat(json!({ "@type": "chatMemberStatusMember" }), permissions);
        let right = rights(&chat, &store);
        for content in [
            ComposedContent::Poll,
            ComposedContent::Checklist,
            ComposedContent::Contact,
            ComposedContent::Location,
        ] {
            assert_eq!(
                composer_denied_content_capability(&right, content),
                None,
                "{content:?} 应该被允许"
            );
        }
    }

    /// 拒绝侧：群级关闭投票位 → 投票 / 清单被拒；名片 / 位置只看 BasicMessages。
    #[test]
    fn composed_content_denied_side() {
        let (chat, store) = group_chat(json!({ "@type": "chatMemberStatusMember" }), writer());
        let right = rights(&chat, &store);
        assert_eq!(
            composer_denied_content_capability(&right, ComposedContent::Poll),
            Some(Capability::Polls)
        );
        assert_eq!(
            composer_denied_content_capability(&right, ComposedContent::Checklist),
            Some(Capability::Polls)
        );
        assert_eq!(
            composer_denied_content_capability(&right, ComposedContent::Contact),
            None
        );
        assert_eq!(
            composer_denied_content_capability(&right, ComposedContent::Location),
            None
        );
    }

    /// 拒绝侧：被禁言（连基本消息都不允许）时四类内容一律先撞 BasicMessages。
    #[test]
    fn composed_content_denied_when_muted() {
        let mut permissions = writer();
        permissions.can_send_polls = Some(true);
        permissions.can_send_basic_messages = Some(false);
        let (chat, store) = group_chat(json!({ "@type": "chatMemberStatusMember" }), permissions);
        let right = rights(&chat, &store);
        for content in [
            ComposedContent::Poll,
            ComposedContent::Checklist,
            ComposedContent::Contact,
            ComposedContent::Location,
        ] {
            assert_eq!(
                composer_denied_content_capability(&right, content),
                Some(Capability::BasicMessages),
                "{content:?} 被禁言时应该拒绝"
            );
        }
    }
}
