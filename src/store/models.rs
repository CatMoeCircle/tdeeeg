//! 数据模型：TDLib `user` / `chat` / `message` 的瘦身视图。

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::Value;

// 消息内容模型在 store::message（内容变体 + TDLib 解析），这里只引用它需要的类型。
use super::message::{ForwardInfo, MessageContent, Reaction, ReplyPreview, SendingState};

/// 消息发送身份（TDLib `MessageSender` 的瘦身版，只保留选择器需要的 id）。
///
/// TDLib 的 `MessageSender` 有两个构造器：`messageSenderUser`（以个人账号发）与
/// `messageSenderChat`（以频道 / 群组身份发）。输入区身份选择器只需要能比较、能发给
/// `setChatMessageSender`，所以在 store 层用这个纯数据枚举，不把 TDLib 类型带进状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MessageSenderId {
    User(i64),
    Chat(i64),
}

impl MessageSenderId {
    /// 从 TDLib `MessageSender` JSON 解析；未知构造器返回 None。
    pub fn from_json(value: &Value) -> Option<Self> {
        match value.get("@type").and_then(Value::as_str)? {
            "messageSenderUser" => {
                let id = int_field(value, "user_id")?;
                (id > 0).then_some(Self::User(id))
            }
            "messageSenderChat" => {
                let id = int_field(value, "chat_id")?;
                (id != 0).then_some(Self::Chat(id))
            }
            _ => None,
        }
    }
}

/// 一张头像照片：TDLib `photo` 里最小够用的信息 + `file` 的下载句柄。
///
/// 头像走「先占位渐变、照片到位后覆盖」：`local_path` 只会在文件**下载完成**时
/// 才有值（直接解码）；否则按 `file_id` 发 `downloadFile`（调度器去重 + 限流），
/// 文件下完由 `updateFile` 回来再刷新。
///
/// 注意身份字段：TDLib 1.8.70 里 `photo` / `chatPhotoInfo` 都**没有 `id` 字段**，
/// 只有 `profilePhoto` 有；消息图片和群/频道头像的 `id` 恒为 0。缓存键一律优先用
/// `file_unique_id`（`file.remote.unique_id`，跨客户端重建也稳定），没有时退回
/// `file_id`（只在当前 TDLib 会话内唯一），`id` 只作为没有 file 时的兜底且不能截断成 i32。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AvatarPhoto {
    /// `profilePhoto.id`；`photo` / `chatPhotoInfo` 没有该字段，为 0。
    pub id: i64,
    /// `photo.minithumbnail.data`（base64 JPEG）：本地还没下好时先糊一层。
    pub mini: Option<Vec<u8>>,
    /// 选中的 `photo.sizes` 档位的 `file.id`（0 = 没有可下载文件）。
    pub file_id: i32,
    /// TDLib `file.remote.unique_id`：跨重启、跨账号都稳定的文件标识（可能为空）。
    ///
    /// `file_id` 只是当前 TDLib 客户端会话内的局部句柄，同一个数字可能在会话内被
    /// 回收后指向另一张照片；`unique_id` 才真正标识这份文件内容。贴图缓存键优先用它。
    pub file_unique_id: String,
    /// 该文件已经**完整**缓存到的本地路径（TDLib 下载完成 / 命中缓存）。
    pub local_path: Option<std::path::PathBuf>,
    /// 动态头像（MPEG4 循环视频）；只有 `chatPhoto` 形态带，见 [AvatarAnimation]。
    pub animation: Option<AvatarAnimation>,
    /// TDLib `has_animation`：这张头像有动态版本，但当前对象只带了静态文件
    /// （`profilePhoto` / `chatPhotoInfo`）。App 据此补拉 full info 拿视频句柄。
    pub has_animation: bool,
}

/// 动态头像的视频文件（TDLib `chatPhoto.animation` / `small_animation`）。
///
/// 只有 `chatPhoto`（`userFullInfo.photo` / `supergroupFullInfo.photo` /
/// `basicGroupFullInfo.photo` / `getChatPhotos`）带这段 MPEG4；
/// `profilePhoto` / `chatPhotoInfo` 只有一个 `has_animation` 布尔，没有文件——
/// 所以会话列表（`chat.photo` 是 `chatPhotoInfo`）永远拿不到动态头像，
/// 只有资料页（走 full info）能播。
///
/// 视频是**独立于静态图**的另一份下载：静态图先上屏，视频落盘后再在它上面循环播放。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvatarAnimation {
    /// 动画文件 `file.id`（与静态头像的 `AvatarPhoto::file_id` 不是同一个文件）。
    pub file_id: i32,
    /// 视频已经**完整**落盘的本地路径（下载完成前为 `None`，此时只画静态图）。
    pub local_path: Option<std::path::PathBuf>,
}

impl AvatarPhoto {
    /// 从 TDLib 的 `photo` 对象里挑一档尺寸：按**最长边**取刚好 ≥ `min_width` 的最小档
    /// （竖图 112×320 的宽只有 112，按宽度挑会直接命中 894×2560 的原图），
    /// 没有更大的就取最大档。
    /// JSON 兼容路径（当前唯一入站实现）。
    fn from_json_legacy(photo: &Value, min_width: i32) -> Option<Self> {
        // TDLib 的头像有三种形态：`photo`（sizes 数组，消息/兼容用户）、
        // `profilePhoto`（small/big，用户与资料相册）、`chatPhoto`（small_file/big_file）。
        if photo.get("sizes").is_none() {
            return Self::from_profile_photo(photo, min_width);
        }
        let id = int_field(photo, "id").unwrap_or(0);
        let mini = photo
            .pointer("/minithumbnail/data")
            .and_then(Value::as_str)
            .and_then(decode_base64);
        let sizes = photo.get("sizes").and_then(Value::as_array);
        let mut best: Option<(&Value, i32)> = None;
        let mut fallback: Option<(&Value, i32)> = None;
        if let Some(sizes) = sizes {
            for size in sizes {
                let width = size.get("width").and_then(Value::as_i64).unwrap_or(0) as i32;
                let height = size.get("height").and_then(Value::as_i64).unwrap_or(0) as i32;
                // 竖图用高度、横图用宽度：统一成「最长边」再比较，避免挑到原图。
                let side = width.max(height);
                if fallback.map(|(_, w)| side > w).unwrap_or(true) {
                    fallback = Some((size, side));
                }
                if side >= min_width && best.map(|(_, w)| side < w).unwrap_or(true) {
                    best = Some((size, side));
                }
            }
        }
        let (size, _) = best.or(fallback)?;
        let photo_file = size.get("photo").unwrap_or(size);
        let file_id = int_at(photo_file, "/photo/id")
            .or_else(|| int_field(photo_file, "id"))
            .unwrap_or(0) as i32;
        let file_unique_id = file_unique_id_of(photo_file);
        let local_path = local_path_from_file(photo_file);
        let animation = animation_of(photo);
        Some(Self {
            id,
            mini,
            file_id,
            file_unique_id,
            local_path,
            // `chatPhoto`（`userFullInfo.photo` / `supergroupFullInfo.photo`，动态头像的
            // 唯一来源）**同时**带 `sizes`（静态档位）和 `animation` / `small_animation`
            // （MPEG4 视频）。它走的就是本条 `sizes` 分支，所以动态句柄必须在这里取；
            // 普通 `photo` 没有这两个键，[animation_of] 返回 None。
            has_animation: animation.is_some()
                || photo
                    .get("has_animation")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            animation,
        })
    }

    /// 从单个 `file` 对象（视频 / 动图 / 文件的 `thumbnail.file`）取缩略图句柄。
    ///
    /// `thumbnail` 只有 width / height / file，没有 `sizes` 数组，不能走 [from_json]；
    /// `mini` 是同一媒体上的 `minithumbnail.data`（base64 JPEG，几十像素），
    /// 文件还没落盘时先当低清底图铺在占位块上。
    /// JSON 兼容路径（当前唯一入站实现）。
    fn from_file_legacy(file: &Value, mini_b64: Option<&str>) -> Option<Self> {
        let file_id = int_field(file, "id").unwrap_or(0) as i32;
        if file_id == 0 {
            return None;
        }
        Some(Self {
            // 消息媒体的 file 没有稳定 photo id，缓存键一律走 file_id。
            id: 0,
            mini: mini_b64.and_then(decode_base64),
            file_id,
            file_unique_id: file_unique_id_of(file),
            local_path: local_path_from_file(file),
            has_animation: false,
            animation: None,
        })
    }
}

impl AvatarPhoto {
    /// TDLib 的 `small` 档名义边长（px，profilePhoto.small / chatPhoto.small_file）。
    ///
    /// `min_width` 不超过它就用 small：列表行 48pt 在 2x 下也才 96px，small 完全够，
    /// 而且文件小、下载快，首帧不必长时间停在渐变占位。资料页 96pt hero 在 2x 下要
    /// 192px，调用方传 >160（例如 192）才需要 big。
    const SMALL_VARIANT_SIDE: i32 = 160;

    /// 从资料页相册的一格（`profilePhoto` / `chatPhoto` / `photo` 三种历史形态）里取头像。
    ///
    /// - `photo`（`sizes` 数组）：消息 / 用户 `profile_photo` 的主流形态；
    /// - `profilePhoto`（`small`/`big` 两个 file）：`getUserProfilePhotos` 的返回值；
    /// - `chatPhoto`（`small_file`/`big_file`）：`getChatPhotos` 的返回值。
    ///
    /// 尺寸按 `min_width` 选档：<= [Self::SMALL_VARIANT_SIDE] 取 small，否则取 big；
    /// 首帧慢，占位 ↔ 真图来回切换更明显。
    /// JSON 兼容路径（当前唯一入站实现）。
    fn from_profile_photo_legacy(value: &Value, min_width: i32) -> Option<Self> {
        if value.get("sizes").is_some() {
            return Self::from_json(value, min_width);
        }
        let id = int_field(value, "id").unwrap_or(0);
        let mini = value
            .pointer("/minithumbnail/data")
            .and_then(Value::as_str)
            .and_then(decode_base64);
        let small = value.get("small").or_else(|| value.get("small_file"));
        let big = value.get("big").or_else(|| value.get("big_file"));
        let selected = if min_width > Self::SMALL_VARIANT_SIDE {
            big.or(small)
        } else {
            small.or(big)
        }?;
        let file_id = int_field(selected, "id").unwrap_or(0) as i32;
        let file_unique_id = file_unique_id_of(selected);
        let local_path = local_path_from_file(selected);
        let animation = animation_of(value);
        Some(Self {
            id,
            mini,
            file_id,
            file_unique_id,
            local_path,
            has_animation: animation.is_some()
                || value
                    .get("has_animation")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            animation,
        })
    }
}

/// `chatPhoto.animation` / `small_animation` → [AvatarAnimation]；没有动态版本返回 None。
///
/// **永远优先 `small_animation`（160×160）**：动态头像只画在
/// 资料页 hero（96pt，2x 下 192px），160 的源放大一点即可；`animation`（最长边可达 1280）
/// 是几 MB 的下载 + 几十 MB 的帧图集，为这点清晰度划不来。只有服务端没给小档时才用大档。
/// JSON 兼容路径（当前唯一入站实现）。
fn animation_of(value: &Value) -> Option<AvatarAnimation> {
    // 小档优先，但小档缺 file / id 无效时继续看大档，不能因为一个坏句柄丢掉整段动画。
    for key in ["small_animation", "animation"] {
        let Some(selected) = value.get(key).filter(|item| item.is_object()) else {
            continue;
        };
        let Some(file) = selected.get("file") else {
            continue;
        };
        let file_id = int_field(file, "id").unwrap_or(0) as i32;
        if file_id == 0 {
            continue;
        }
        return Some(AvatarAnimation {
            file_id,
            local_path: local_path_from_file(file),
        });
    }
    None
}

/// `file.remote.unique_id`：TDLib 保证「同一个文件永远同一个值、跨用户跨重启稳定」。
/// 未知构造器 / 字段缺失 / 空串返回空串，调用方据此退回 `file_id`。
fn file_unique_id_of(file: &Value) -> String {
    file.pointer("/remote/unique_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// 解 TDLib 的 minithumbnail（标准 base64）；
/// 解码失败返回 `None`，调用方退回渐变占位。
pub(crate) fn decode_base64(text: &str) -> Option<Vec<u8>> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut lookup = [255u8; 256];
    for (i, byte) in TABLE.iter().enumerate() {
        lookup[*byte as usize] = i as u8;
    }
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut bits = 0;
    for byte in text.bytes() {
        if byte == b'=' || byte == b'\n' || byte == b'\r' {
            continue;
        }
        let value = lookup[byte as usize];
        if value == 255 {
            return None;
        }
        acc = (acc << 6) | value as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// TDLib `file` 对象是否已经完整落盘，可以安全读取 `local.path`。
///
/// 只看 `path` 非空是不够的：下载中的文件也可能带 path（前缀数据），直接读会把
/// 半张 JPEG 解码成「加载一半」的灰边图，而且解码结果会被缓存、之后不会再刷新。
/// 优先认 `local.is_downloading_completed`；没有该字段的老格式用
/// `downloaded_size >= size` 兜底。
/// JSON 兼容路径（当前唯一入站实现）。
pub(crate) fn file_downloaded_legacy(file: &Value) -> bool {
    let Some(local) = file.get("local") else {
        return false;
    };
    let path = local
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if path.is_empty() {
        return false;
    }
    match local
        .get("is_downloading_completed")
        .and_then(Value::as_bool)
    {
        Some(completed) => completed,
        None => {
            let size = file.get("size").and_then(int_of).unwrap_or(0);
            let downloaded = local.get("downloaded_size").and_then(int_of).unwrap_or(0);
            size == 0 || downloaded >= size
        }
    }
}

/// 只返回「下载完成」的本地路径；下载中 / 没有文件时返回 `None`。
/// JSON 兼容路径（当前唯一入站实现）。
fn local_path_from_file_legacy(file: &Value) -> Option<PathBuf> {
    if !file_downloaded(file) {
        return None;
    }
    let path = file
        .pointer("/local/path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())?;
    Some(PathBuf::from(path))
}

/// `verificationStatus`（TDLib 1.8.70）：蓝 V / 诈骗 / 虚假 / 第三方机构认证自定义 emoji。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VerificationStatus {
    pub is_verified: bool,
    pub is_scam: bool,
    pub is_fake: bool,
    /// `bot_verification_icon_custom_emoji_id`（0/缺省 → None）：
    /// 有值时名称左侧画自定义 emoji，并**替代**蓝 V（款规则）。
    pub custom_icon_emoji_id: Option<i64>,
}

impl VerificationStatus {
    /// 解析 TDLib `verification_status` 对象（缺失 / null 返回 None）。
    /// JSON 兼容路径（当前唯一入站实现）。
    fn from_json_legacy(value: Option<&Value>) -> Option<Self> {
        let status = value?;
        if status.is_null() {
            return None;
        }
        let flag = |key: &str| status.get(key).and_then(Value::as_bool).unwrap_or(false);
        Some(Self {
            is_verified: flag("is_verified"),
            is_scam: flag("is_scam"),
            is_fake: flag("is_fake"),
            custom_icon_emoji_id: int_field(status, "bot_verification_icon_custom_emoji_id")
                .filter(|id| *id > 0),
        })
    }

    /// chat 对象的兼容解析：优先 `verification_status`，兼容 chat 上的
    /// `is_verified` / `is_scam`，以及 `type` 里的 Scam / Fake 标记。
    /// JSON 兼容路径（当前唯一入站实现）。
    fn from_chat_json_legacy(chat: &Value) -> Self {
        let mut status = Self::from_json(chat.get("verification_status")).unwrap_or_default();
        let flag = |key: &str| chat.get(key).and_then(Value::as_bool).unwrap_or(false);
        status.is_verified |= flag("is_verified");
        status.is_scam |= flag("is_scam");
        status.is_fake |= flag("is_fake");
        if let Some(type_kind) = chat.pointer("/type/@type").and_then(Value::as_str) {
            status.is_scam |= type_kind.contains("Scam");
            status.is_fake |= type_kind.contains("Fake");
        }
        status
    }
}

/// `userFullInfo.bot_verification`：由认证 bot 提供的机构认证。
///
/// 陌生人账号信息卡底部的「官方 / 非官方账号」判定用它，不是蓝 V
/// `user.verification_status.is_verified`。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BotVerificationView {
    pub bot_user_id: i64,
    pub icon_custom_emoji_id: i64,
    pub custom_description: String,
}

impl BotVerificationView {
    /// JSON 兼容路径：`bot_verification` 缺失 / null 返回 None。
    pub fn from_json(value: Option<&Value>) -> Option<Self> {
        let value = value.filter(|value| !value.is_null())?;
        Some(Self {
            bot_user_id: int_field(value, "bot_user_id").unwrap_or(0),
            icon_custom_emoji_id: int_field(value, "icon_custom_emoji_id").unwrap_or(0),
            custom_description: value
                .pointer("/custom_description/text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_owned(),
        })
    }
}

/// `accountInfo`（只随 `chatActionBarReportAddBlock.account_info` 下发）：
/// 陌生人发起会话时的注册年月、手机号国家码，以及姓名 / 头像最近修改时间。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountInfoView {
    pub registration_month: i32,
    pub registration_year: i32,
    pub phone_country_code: String,
    pub last_name_change_date: i64,
    pub last_photo_change_date: i64,
}

impl AccountInfoView {
    /// JSON 兼容路径：null / 缺失返回 None。
    pub fn from_json(value: Option<&Value>) -> Option<Self> {
        let value = value.filter(|value| !value.is_null())?;
        value.as_object()?;
        Some(Self {
            registration_month: int_field(value, "registration_month").unwrap_or(0) as i32,
            registration_year: int_field(value, "registration_year").unwrap_or(0) as i32,
            phone_country_code: value
                .get("phone_number_country_code")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_ascii_uppercase(),
            last_name_change_date: int_field(value, "last_name_change_date").unwrap_or(0),
            last_photo_change_date: int_field(value, "last_photo_change_date").unwrap_or(0),
        })
    }

    /// 注册年月是否可用（TDLib：未知为 0）。
    pub fn shows_registration(&self) -> bool {
        self.registration_year != 0 && (1..=12).contains(&self.registration_month)
    }
}

/// `chat.action_bar` 中与陌生人会话相关的分支。
///
/// 显隐与按钮权限只由这个 TDLib 能力信号决定，不再用 `!is_contact` 近似（V1）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ChatActionBarInfo {
    /// 没有操作栏（`action_bar` 为 null / 缺失）。
    #[default]
    None,
    /// `chatActionBarAddContact`：只能添加联系人。
    AddContact,
    /// `chatActionBarReportAddBlock`：可举报 / 屏蔽，可添加联系人；`account_info` 非空时
    /// 同时显示陌生人账号信息卡。
    ReportAddBlock {
        can_unarchive: bool,
        account_info: Option<AccountInfoView>,
    },
    /// 其它 TDLib 分支（邀请成员 / 入群申请 / 举报垃圾 / 分享手机号 / 新版本的机器人邀请）。
    /// 本端暂不渲染操作栏，但不能把它当成 `None` 里的旧状态继续显示。
    Other,
}

impl ChatActionBarInfo {
    /// JSON 兼容路径：null / 缺失 = None。
    pub fn from_json(value: Option<&Value>) -> Self {
        let Some(value) = value.filter(|value| !value.is_null()) else {
            return Self::None;
        };
        match value
            .get("@type")
            .and_then(Value::as_str)
            .unwrap_or_default()
        {
            "chatActionBarAddContact" => Self::AddContact,
            "chatActionBarReportAddBlock" => Self::ReportAddBlock {
                can_unarchive: value
                    .get("can_unarchive")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                account_info: AccountInfoView::from_json(value.get("account_info")),
            },
            "" => Self::None,
            _ => Self::Other,
        }
    }

    /// 报告「添加 / 屏蔽」操作栏的数据（非这两类返回 None）。
    pub fn is_report_add_block(&self) -> bool {
        matches!(self, Self::ReportAddBlock { .. })
    }
}

/// `emojiStatus.type` → 自定义 emoji id（普通自定义状态与升级礼物都支持）。
/// JSON 兼容路径（当前唯一入站实现）。
fn emoji_status_custom_id_legacy(status: Option<&Value>) -> Option<i64> {
    let status = status?;
    let type_obj = status.get("type");
    let kind = type_obj
        .and_then(|t| t.get("@type"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let id = match kind {
        "emojiStatusTypeCustomEmoji" => type_obj.and_then(|t| int_field(t, "custom_emoji_id")),
        "emojiStatusTypeUpgradedGift" => type_obj.and_then(|t| {
            int_field(t, "model_custom_emoji_id").or_else(|| int_field(t, "symbol_custom_emoji_id"))
        }),
        _ => None,
    };
    id.filter(|id| *id > 0)
}

/// 头像渐变色板的大小（与 `theme::AVATAR_GRADIENTS` 的 7 组内置色一一对应）。
pub const AVATAR_GRADIENT_COUNT: u8 = 7;

/// TDLib 强调色 → 头像渐变下标。
///
/// 1. `profile_accent_color_id` 有效（≥0）时优先，否则回退 `accent_color_id`（-1 = 未设置）；
/// 2. 0..=6 直接映射内置 7 色渐变；
/// 3. 自定义 id（≥7）在 走 `updateProfileAccentColors` 下发的色表；本仓库还没接这份
///    色表，先回退内置第 5 号蓝（等待 `updateProfileAccentColors` 接线）；
/// 4. 两个 id 都无效时按名字哈希。
pub fn avatar_accent_index(profile_accent: i32, accent: i32, title: &str) -> u8 {
    let effective = if profile_accent >= 0 {
        profile_accent
    } else {
        accent
    };
    if (0..i32::from(AVATAR_GRADIENT_COUNT)).contains(&effective) {
        return effective as u8;
    }
    if effective >= i32::from(AVATAR_GRADIENT_COUNT) {
        return 5;
    }
    avatar_title_index(title)
}

/// 名字 → 内置渐变下标。
pub fn avatar_title_index(title: &str) -> u8 {
    let mut hash: u32 = 0;
    for ch in title.chars() {
        hash = hash.wrapping_mul(31).wrapping_add(ch as u32);
    }
    (hash % u32::from(AVATAR_GRADIENT_COUNT)) as u8
}

/// `first last` 形式的展示名（名字哈希 / 头像首字母共用）。
fn user_display_name(first_name: &str, last_name: &str) -> String {
    match (first_name.trim(), last_name.trim()) {
        ("", last) => last.to_owned(),
        (first, "") => first.to_owned(),
        (first, last) => format!("{first} {last}"),
    }
}

#[derive(Debug, Clone, Default)]
pub struct UserInfo {
    pub id: i64,
    /// 账号按「已注销」处理：`userTypeDeleted`，以及 TDLib 要求同样处理的「空用户」
    /// `userTypeUnknown`（`assets/td_api.tl`：除 id 外没有任何资料，
    /// "must be handled like a deleted user"）。姓名 / 手机号 / 头像都不可用。
    pub deleted: bool,
    /// TDLib `userTypeUnknown` 占位对象：显示上按已注销处理，但仍可调用一次 `getUser`
    /// 从服务器补全。请求去重不能把它当成已加载用户，否则 bot 活跃数 / 客服状态永远拿不到。
    pub needs_fetch: bool,
    pub first_name: String,
    pub last_name: String,
    pub username: Option<String>,
    /// `usernames.active_usernames` 的第一项：Unigram 的 `HasActiveUsername` 用它做
    /// 机器人类型后缀判定（`agent` / `ai` / `app` / `game` / `gay`），不看 `editable_username`。
    pub active_username: Option<String>,
    /// `usernames.active_usernames` 全量顺序：第一项是主用户名，其余是资料页的附加用户名。
    pub active_usernames: Vec<String>,
    /// `usernames.collectible_usernames`：Fragment 收藏用户名，资料页与活跃用户名合并展示。
    pub collectible_usernames: Vec<String>,
    /// 手机号（TDLib 只在联系人/自己且可见时返回；资料页 full info 接入后使用）。
    pub phone: Option<String>,
    /// 是否在通讯录里（资料页 / 搜索后续使用）。
    pub is_contact: bool,
    /// `userFullInfo.set_chat_background`：对方是否允许别人给他设置聊天背景。
    ///
    /// 「为此聊天设置了新壁纸」服务消息卡片的「移除」按钮需要它
    /// （当前会话使用同一张壁纸且对方允许设背景时显示「移除」）。
    /// 取不到 full info 时保持 `true`。
    pub set_chat_background: bool,
    /// 双向联系人：对方也把你加进了通讯录（TDLib `is_mutual_contact`）。
    ///
    /// 联系人页右侧的「互为联系人」指示器只看这个字段，不看在线状态。
    pub is_mutual_contact: bool,
    /// 头像渐变下标：TDLib `profile_accent_color_id` 优先、`accent_color_id` 兜底，
    /// 都无效时按名字哈希（语义同 +）。
    pub accent: u8,
    /// 回复头 / 链接预览底纹的自定义 emoji id（`background_custom_emoji_id`；0 → None）。
    pub background_emoji: Option<i64>,
    /// 资料页背景平铺的 custom emoji id（`profile_background_custom_emoji_id`；0 → None）。
    pub profile_background_emoji: Option<i64>,
    /// 是否在线（`userStatusOnline`）。
    pub online: bool,
    /// 离线时最后在线时间（Unix 秒）。
    pub last_seen: Option<i64>,
    /// TDLib 的在线状态种类（精确的离线时间在 [UserInfo::last_seen]）。
    ///
    /// 文案不在数据层写死
    /// 这样切语言后状态行会跟着变，而不是永远停在解析时的中文。
    pub presence: Presence,
    /// 头像照片（`profile_photo`）；没有头像时为 `None`，退回渐变 + 首字母。
    pub photo: Option<AvatarPhoto>,
    /// 会员（Premium）：昵称旁的 emoji 状态槽位 / 星标。
    pub is_premium: bool,
    /// 会员 emoji 状态的自定义 emoji id（`emojiStatusTypeCustomEmoji` / 升级礼物模型 emoji）。
    pub emoji_status: Option<i64>,
    /// `verification_status`：蓝 V / 诈骗 / 虚假 / 机构认证自定义 emoji。
    pub verification: VerificationStatus,
    /// `userTypeBot`
    pub is_bot: bool,
    /// bot 有主 Mini App（`userTypeBot.has_main_web_app`）
    pub has_main_web_app: bool,
    /// bot 可加入群组（`userTypeBot.can_join_groups`）
    pub can_join_groups: bool,
    /// bot 近期活跃用户数（`userTypeBot.active_user_count`；0 = 未知）。
    /// 页头副标题按 Unigram `LastSeenConverter.GetLabel` 优先显示 `BotDAU`。
    pub bot_active_user_count: i32,
    /// bot 能否读取群里所有消息（`userTypeBot.can_read_all_group_messages`）：
    /// Unigram 非详情场景的 `BotStatusRead` / `BotStatusCantRead` 依据。
    pub bot_can_read_all_group_messages: bool,
    /// 官方支持账号
    pub is_support: bool,
    /// `userFullInfo.bot_verification`：由认证 bot 提供的机构认证。
    ///
    /// 缺失 / None 表示未认证（陌生人账号信息卡显示 `ContactInfoNotVerified`）。
    pub bot_verification: Option<BotVerificationView>,
    /// `userFullInfo.group_in_common_count`：与当前账号的共同群组数（0 不显示该行）。
    pub group_in_common_count: i32,
    /// TDLib `user.have_access == false`：用户不可访问，对象里只有 id 等占位字段。
    ///
    /// 频道消息的转发来源 / via bot 常是这种占位用户（例如隐私设置不允许查看）。
    /// `td_api.tl` 明确要求这种 id 不能传给任何方法，所以不能再对它发
    /// `getUser` / `getUserFullInfo`，否则每次打开频道都会刷 400
    /// "Have no access to the user"。
    pub inaccessible: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Presence {
    /// `userStatusOnline`
    Online,
    /// `userStatusOffline`（精确时间在 `UserInfo::last_seen`）
    Offline,
    /// `userStatusRecently`
    Recently,
    /// `userStatusLastWeek`
    LastWeek,
    /// `userStatusLastMonth`
    LastMonth,
    /// `userStatusEmpty` / 未知
    #[default]
    Empty,
}

/// JSON 兼容路径：`user.status` 对象（`updateUserStatus` 的 JSON 形状）。
fn user_status_from_json_legacy(status: Option<&Value>) -> (bool, Option<i64>, Presence) {
    let status_kind = status
        .and_then(|status| status.get("@type"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    match status_kind {
        "userStatusOnline" => (true, None, Presence::Online),
        "userStatusOffline" => (
            false,
            status
                .and_then(|status| status.get("was_online"))
                .and_then(Value::as_i64),
            Presence::Offline,
        ),
        "userStatusRecently" => (false, None, Presence::Recently),
        "userStatusLastWeek" => (false, None, Presence::LastWeek),
        "userStatusLastMonth" => (false, None, Presence::LastMonth),
        _ => (false, None, Presence::Empty),
    }
}

/// 当前 Unix 秒：状态文案要按「现在」算相对时间。
pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

/// TDLib 默认服务通知账号：`OptionManager` 把 `telegram_service_notifications_chat_id`
/// 设为 `UserManager::get_service_notifications_user_id()`（777000），该合成用户的
/// `phone_number` 是 `"42777"`。
pub const SERVICE_NOTIFICATIONS_USER_ID: i64 = 777000;

/// Telegram 官方客户端（Telegram-Android `UserObject.isService` /
/// `ChatAvatarContainer`）按 `ServiceNotifications` 展示的固定账号：
/// 777000（Telegram）、333000、42777（Telegram 官方电话号 / 通知账号）。
pub const SERVICE_NOTIFICATIONS_USER_IDS: [i64; 3] = [SERVICE_NOTIFICATIONS_USER_ID, 333000, 42777];

/// Telegram 官方客服账号兜底（Telegram-Android `MessagesController.isSupportUser`）。
///
/// 正常情况下 TDLib `user.is_support` 已足够（Unigram 只读这个字段）；这里补的是
/// 用户资料未缓存或旧数据没带 support 标志时仍需显示的官方账号。
pub const TELEGRAM_SUPPORT_USER_IDS: [i64; 29] = [
    777000, 333000, 4240000, 4244000, 4245000, 4246000, 410000, 420000, 431000, 431415000, 434000,
    4243000, 439000, 449000, 450000, 452000, 454000, 4254000, 455000, 460000, 470000, 479000,
    796000, 482000, 490000, 496000, 497000, 498000, 4298000,
];

/// TDLib `UserManager::get_replies_bot_user_id()`：正式 DC 1271266957 / 测试 DC 708513。
pub const REPLIES_BOT_USER_IDS: [i64; 2] = [1271266957, 708513];

/// TDLib `UserManager::get_verification_codes_bot_user_id()`。
pub const VERIFICATION_CODES_BOT_USER_ID: i64 = 489000;

/// 官方服务通知账号：固定官方集合 ∪ TDLib `telegram_service_notifications_chat_id`。
pub fn is_service_notifications_id(id: i64, configured_id: Option<i64>) -> bool {
    id != 0 && (SERVICE_NOTIFICATIONS_USER_IDS.contains(&id) || configured_id == Some(id))
}

/// Replies bot（副标题置空）：固定 TDLib id ∪ option `replies_bot_chat_id`。
pub fn is_replies_bot_id(id: i64, configured_id: Option<i64>) -> bool {
    id != 0 && (REPLIES_BOT_USER_IDS.contains(&id) || configured_id == Some(id))
}

/// Verification codes bot（副标题置空）：固定 TDLib id ∪ option `verification_codes_bot_chat_id`。
pub fn is_verification_codes_bot_id(id: i64, configured_id: Option<i64>) -> bool {
    id != 0 && (id == VERIFICATION_CODES_BOT_USER_ID || configured_id == Some(id))
}

/// 官方客服账号（TDLib `user.is_support` ∪ Android `isSupportUser` 固定 ID 兜底）。
pub fn is_support_account(id: i64, is_support: bool) -> bool {
    is_support || (id != 0 && TELEGRAM_SUPPORT_USER_IDS.contains(&id))
}

impl UserInfo {
    pub fn display(&self) -> String {
        if self.deleted {
            return crate::i18n::tr("HiddenName", "HiddenName");
        }
        let name = format!("{} {}", self.first_name, self.last_name);
        let name = name.trim();
        if !name.is_empty() {
            return name.to_owned();
        }
        self.username
            .clone()
            .unwrap_or_else(|| format!("用户 {}", self.id))
    }

    /// 消息头等紧凑场景使用的短名：优先 first name，缺失时退回完整显示名。
    pub fn short_display(&self) -> String {
        if self.deleted {
            return self.display();
        }
        let first = self.first_name.trim();
        if !first.is_empty() {
            return first.to_owned();
        }
        self.display()
    }

    /// 是否为普通用户账号（对应TDLib /）。
    ///
    /// bot、已注销账号、官方支持账号（`user.is_support` / 官方客服 ID 兜底）、
    /// 官方服务通知账号（333000 / 777000 / 42777）都不是可以展示「在线」的普通用户。
    /// `user.Type is UserTypeRegular && user.Id != MyId && !user.IsSupport` 时显示。
    pub fn is_regular_user(&self) -> bool {
        !self.is_bot
            && !is_support_account(self.id, self.is_support)
            && !self.deleted
            && !is_service_notifications_id(self.id, None)
    }

    /// 头像右下角 / 资料页状态行是否显示在线绿点（实体类型门控后的在线态）。
    ///
    /// 只有普通用户账号在线才为 true；bot / 群组 / 频道 / 服务身份都不显示绿点。
    pub fn shows_online_dot(&self) -> bool {
        self.online && self.is_regular_user()
    }

    /// 联系人列表 / 资料页的状态文案；`now` 是当前 Unix 秒。
    ///
    /// 规则与 Unigram `LastSeenConverter.GetLabel(user, details: true, relative: true)` 对齐：
    /// 1. 官方服务通知账号（333000 / 777000 / 42777）→ `ServiceNotifications`；
    /// 2. `user.is_support` / 官方客服 ID → `SupportStatus`；
    /// 3. `userTypeBot` → `BotDAU`（`active_user_count > 0`）→ 按首个活跃用户名后缀
    ///    `agent` / `ai` / `app` / `game` / `gay` 取 `BotType*` → `Bot`；
    /// 4. 普通账号才展示在线 / 最后在线时间。
    ///
    /// `Online` / `LastSeenNow` / `LastSeenMinutes` / `Lately` / `WithinAWeek` /
    /// `WithinAMonth` / `ALongTimeAgo`，不再自己维护「最近在线 xx 分钟前」这类措辞。
    /// 「离线但在今天/昨天」用 `LastSeenFormatted` + 本地日期；这里还没有日期格式化
    /// 链路，先用 `LastSeenHours` 兜底（key 与英文值同样来自语言包）。
    pub fn status_text(&self, now: i64) -> String {
        use crate::i18n::{tr, tr_plural, tr_plural_grouped};
        if self.needs_fetch {
            return String::new();
        }
        if is_service_notifications_id(self.id, None) {
            return tr("ServiceNotifications", "Service notifications");
        }
        if is_support_account(self.id, self.is_support) {
            return tr("SupportStatus", "support");
        }
        if self.is_bot {
            if self.bot_active_user_count > 0 {
                return tr_plural_grouped(
                    "BotDAU",
                    "{n} 位月活用户",
                    i64::from(self.bot_active_user_count),
                );
            }
            let username = self
                .active_username
                .as_deref()
                .unwrap_or_default()
                .trim()
                .trim_start_matches('@')
                .to_ascii_lowercase();
            if username.ends_with("agent") {
                return tr("BotTypeAgent", "Agent");
            } else if username.ends_with("ai") {
                return tr("BotTypeAI", "AI");
            } else if username.ends_with("app") {
                return tr("BotTypeApp", "App");
            } else if username.ends_with("game") {
                return tr("BotTypeGame", "Game");
            } else if username.ends_with("gay") {
                return tr("BotTypeNonBinary", "Non-binary");
            }
            return tr("Bot", "bot");
        }
        if self.online {
            return tr("Online", "Online");
        }
        if let Some(ts) = self.last_seen {
            let delta = (now - ts).max(0);
            return match delta {
                0..=59 => tr("LastSeenNow", "LastSeenNow"),
                60..=3599 => tr_plural("LastSeenMinutes", "最近 {0} 分钟前上线", delta / 60),
                3600..=86_399 => tr_plural("LastSeenHours", "最近 {0} 小时前上线", delta / 3600),
                86_400..=604_799 => tr("WithinAWeek", "WithinAWeek"),
                604_800..=2_591_999 => tr("WithinAMonth", "WithinAMonth"),
                _ => tr("ALongTimeAgo", "ALongTimeAgo"),
            };
        }
        match self.presence {
            Presence::Online => tr("Online", "Online"),
            Presence::Recently => tr("Lately", "Lately"),
            Presence::LastWeek => tr("WithinAWeek", "WithinAWeek"),
            Presence::LastMonth => tr("WithinAMonth", "WithinAMonth"),
            Presence::Offline | Presence::Empty => tr("ALongTimeAgo", "ALongTimeAgo"),
        }
    }

    /// JSON 兼容路径（当前唯一入站实现）。
    fn from_json_legacy(user: &Value) -> Option<Self> {
        let id = user.get("id")?.as_i64()?;
        let (online, last_seen, presence) = user_status_from_json_legacy(user.get("status"));
        let type_kind = user
            .pointer("/type/@type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        // TDLib `userTypeUnknown` 是「空用户」：除 id 外没有任何资料，td_api.tl 明确要求
        // 「must be handled like a deleted user」，所以它和 `userTypeDeleted` 共用同一个判定
        // （幽灵头像 / 「已注销账户」标题 / 不展示在线态）。
        let needs_fetch = type_kind == "userTypeUnknown";
        let deleted = type_kind == "userTypeDeleted" || needs_fetch;
        let is_bot = type_kind.contains("Bot");
        let is_support = user
            .get("is_support")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        // 非普通用户账号不保留在线态（bot / 已注销 / 官方支持 / 官方服务通知账号）。
        let is_regular =
            !is_bot && !deleted && !is_support && !is_service_notifications_id(id, None);
        let presence = if is_regular {
            presence
        } else {
            Presence::Empty
        };
        let (active_usernames, collectible_usernames) = usernames_from_json(user);
        let active_username = active_usernames.first().cloned();
        // `editable_username` 缺失时退回第一个活跃用户名：via bot 后缀只认同活跃用户名。
        let username = user
            .pointer("/usernames/editable_username")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .or_else(|| active_username.clone());
        Some(Self {
            id,
            deleted,
            needs_fetch,
            inaccessible: user.get("have_access").and_then(Value::as_bool) == Some(false),
            first_name: str_field(user, "first_name"),
            last_name: str_field(user, "last_name"),
            username,
            active_username,
            active_usernames,
            collectible_usernames,
            phone: user
                .get("phone_number")
                .and_then(Value::as_str)
                .filter(|phone| !phone.is_empty())
                .map(str::to_owned),
            is_contact: user
                .get("is_contact")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            // `user` 对象里没有这个字段（它在 `userFullInfo` 上），先按「允许」初始化；
            // 拉到 full info 后由 `ChatStore::apply_user_full` 覆盖。
            set_chat_background: user
                .pointer("/set_chat_background")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            is_mutual_contact: user
                .get("is_mutual_contact")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            accent: avatar_accent_index(
                int_field(user, "profile_accent_color_id")
                    .map(|id| id.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
                    .unwrap_or(-1),
                int_field(user, "accent_color_id")
                    .map(|id| id.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
                    .unwrap_or(-1),
                &user_display_name(
                    &str_field(user, "first_name"),
                    &str_field(user, "last_name"),
                ),
            ),
            background_emoji: int_field(user, "background_custom_emoji_id")
                .filter(|emoji_id| *emoji_id > 0),
            profile_background_emoji: int_field(user, "profile_background_custom_emoji_id")
                .filter(|emoji_id| *emoji_id > 0),
            online: online && is_regular,
            last_seen,
            presence,
            photo: user
                .get("profile_photo")
                .filter(|photo| !photo.is_null())
                .and_then(|photo| AvatarPhoto::from_json(photo, 160)),
            is_premium: user
                .get("is_premium")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            emoji_status: emoji_status_custom_id(user.get("emoji_status")),
            verification: VerificationStatus::from_json(user.get("verification_status"))
                .unwrap_or_default(),
            is_bot,
            has_main_web_app: user
                .pointer("/type/has_main_web_app")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            can_join_groups: user
                .pointer("/type/can_join_groups")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            bot_active_user_count: int_at(user, "/type/active_user_count")
                .unwrap_or(0)
                .clamp(0, i32::MAX as i64) as i32,
            bot_can_read_all_group_messages: user
                .pointer("/type/can_read_all_group_messages")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            is_support,
            bot_verification: None,
            group_in_common_count: 0,
        })
    }
}

/// 会话类型（列表头像、角标和交互差异都靠它区分）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChatKind {
    #[default]
    Private,
    Group,
    Channel,
    Bot,
    Saved,
    Secret,
}

impl ChatKind {
    /// 是否可能显示在线绿点：只有对方是用户账号的私聊 / 私密聊天。
    ///
    /// 群组 / 频道 / 收藏 / bot 会话的消息来源不是「在线用户」，一律不显示
    /// （只有 成功且 才画徽标）。
    pub fn allows_online_dot(self) -> bool {
        matches!(self, ChatKind::Private | ChatKind::Secret)
    }
}

/// 会话详情页头副标题的输入快照（纯数据，便于单测）。
///
/// 规则对齐 Unigram + Telegram-Android：
/// - `LastSeenConverter.GetLabel(user, details: true, relative: true)`，
///   服务通知账号取 Telegram-Android `UserObject.isService` 的 333000 / 777000 / 42777，
///   外加 TDLib `telegram_service_notifications_chat_id` 配置值；
/// - `DialogViewModel.LastSeen` / `Subtitle`；
/// - `ChatView.UpdateUserStatus`（MyId / Replies / Verification bot 置空；
///   Replies = 708513 / 1271266957，Verification = 489000，或对应 TDLib option）；
/// - `ChatView.UpdateBasicGroup`（Left / Banned → `YouLeft`）；
/// - `ChatView.UpdateSupergroup`（`Members` / `Subscribers`）；
/// - `ChatView.Handle(UpdateChatOnlineMemberCount)`（群组 > 1 时 `"{LastSeen}, {OnlineCount}"`；
///   频道只显示 `Subscribers`，对齐 Telegram-Android `getChatSubtitle`）。
#[derive(Debug, Clone, Copy, Default)]
pub struct ChatHeaderSubtitleInput<'a> {
    pub kind: ChatKind,
    pub typing: bool,
    pub boot_error: Option<&'a str>,
    pub direct_messages_group: bool,
    /// `supergroupFullInfo.member_count` / `basicGroupFullInfo.members.len()` 优先。
    pub member_count: Option<i32>,
    /// `updateChatOnlineMemberCount.online_member_count`（0 = 未知）。
    pub online_member_count: i32,
    /// 普通群（未升级为超级群）当前用户是 Left / Banned。
    pub basic_group_left: bool,
    /// 私聊 / 秘密聊天 / bot 的 `UserInfo::status_text()` 结果。
    pub user_status: Option<&'a str>,
    /// `chat_id` / `user_id` 命中官方服务通知账号（含未缓存 user 的情况）。
    pub is_service_notifications: bool,
    pub is_replies_bot: bool,
    pub is_verification_codes_bot: bool,
}

/// 会话详情页头副标题（不画类型名兜底：群 / 频道给计数，官方 / bot 给状态）。
pub fn chat_header_subtitle(input: ChatHeaderSubtitleInput<'_>) -> String {
    use crate::i18n::{tr, tr_plural_grouped};
    if input.typing {
        return tr("Typing", "AreTyping");
    }
    if let Some(error) = input.boot_error {
        return error.to_owned();
    }
    if input.direct_messages_group {
        return tr("ChatMessageSuggestions", "MonoforumMessages");
    }
    match input.kind {
        ChatKind::Saved => String::new(),
        ChatKind::Private | ChatKind::Secret => {
            // user 尚未缓存时 ChatStore 还来不及把 bot 会话纠正成 ChatKind::Bot，
            // Replies / Verification bot 仍必须置空副标题（对齐 Unigram ChatView）。
            if input.is_replies_bot || input.is_verification_codes_bot {
                return String::new();
            }
            if input.is_service_notifications {
                return tr("ServiceNotifications", "Service notifications");
            }
            input.user_status.map(str::to_owned).unwrap_or_default()
        }
        ChatKind::Bot => {
            if input.is_replies_bot || input.is_verification_codes_bot {
                return String::new();
            }
            if input.is_service_notifications {
                return tr("ServiceNotifications", "Service notifications");
            }
            input
                .user_status
                .map(str::to_owned)
                .unwrap_or_else(|| tr("Bot", "bot"))
        }
        ChatKind::Group | ChatKind::Channel => {
            if input.kind == ChatKind::Group && input.basic_group_left {
                return tr("YouLeft", "YouLeft");
            }
            let Some(count) = input.member_count.filter(|count| *count > 0) else {
                return String::new();
            };
            let members = if input.kind == ChatKind::Channel {
                tr_plural_grouped("Subscribers", "{n} 位订阅者", i64::from(count))
            } else {
                tr_plural_grouped("Members", "{n} 位成员", i64::from(count))
            };
            if input.kind == ChatKind::Group && input.online_member_count > 1 {
                let online = tr_plural_grouped(
                    "OnlineCount",
                    "{n} 人在线",
                    i64::from(input.online_member_count),
                );
                format!("{members}, {online}")
            } else {
                members
            }
        }
    }
}

/// 秘密聊天加密状态（TDLib `secretChat.state`）。
///
/// `None` = 还不知道（非秘密聊天 / 尚未收到
/// `getSecretChat` 或 `updateSecretChat`），按**可用**处理：
/// 只有 Pending / Closed 时才换掉输入条。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SecretChatState {
    #[default]
    None,
    /// `secretChatStatePending`：还在交换加密密钥。
    Pending,
    /// `secretChatStateReady`：可以收发消息。
    Ready,
    /// `secretChatStateClosed`：秘密聊天已被取消 / 关闭。
    Closed,
}

impl SecretChatState {
    /// `secretChat.state.@type` → 状态；未知类型或缺失一律 `None`。
    ///
    /// chat 对象本身不带 state，所以这个解析只吃 `secretChat` 对象
    /// （`getSecretChat` 回包与 `updateSecretChat.secret_chat`）。
    pub fn from_json(secret_chat: &Value) -> Self {
        match secret_chat
            .pointer("/state/@type")
            .and_then(Value::as_str)
            .unwrap_or_default()
        {
            "secretChatStatePending" => Self::Pending,
            "secretChatStateReady" => Self::Ready,
            "secretChatStateClosed" => Self::Closed,
            _ => Self::None,
        }
    }
}

/// 一个 `secretChat` 对象里底栏状态条需要的两个字段。
///
/// TDLib 文档：`updateSecretChat` **保证在 secret chat id 出现在会话之前到达**，
/// 所以 [crate::store::chats::ChatStore] 先按 secret chat id 缓存这一份，
/// 会话（`updateNewChat` / `getChat`）落地时再回填到 [ChatItem]。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SecretChatInfo {
    /// 加密状态（`state.@type`）。
    pub state: SecretChatState,
    /// `secretChat.is_outbound`：这条秘密聊天由**自己**发起。
    pub is_outbound: bool,
}

impl SecretChatInfo {
    /// 解析 `secretChat` 对象的 `state` 与 `is_outbound`。
    pub fn from_json(secret_chat: &Value) -> Self {
        Self {
            state: SecretChatState::from_json(secret_chat),
            is_outbound: secret_chat
                .get("is_outbound")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }
}

/// 最后一条消息的媒体类型，列表预览缩略图/图标用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MediaKind {
    #[default]
    Photo,
    Video,
    Sticker,
    Voice,
    File,
    Link,
}

/// 会话在某个聊天文件夹 list 里的位置（TDLib `chatPosition`）。
///
/// TDLib 每个 chat list（主列表 / 归档 / 每个聊天文件夹）的 `order` 与
/// `is_pinned` 都是**独立编号**：主列表 / 归档的位置落在 [ChatItem] 的
/// `order` / `pinned`，聊天文件夹的位置只落在这里，两边不能互相覆盖
/// （否则分组里的排序会跟着主列表跑，分组内单独置顶的会话也会丢图钉）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FolderPosition {
    /// 聊天文件夹 id（`chat_folder_id`）。
    pub folder_id: i32,
    /// 该 list 内的排序值（TDLib：按 (order, chat.id) 倒序，越大越靠前）。
    pub order: i64,
    /// 该 list 内的置顶（只对这一条 list 生效）。
    pub pinned: bool,
}

/// 主对话列表的一行。
///
/// 前一段是 TDLib JSON 直出的旧字段（保持原有语义不变），
/// 后一段是列表 UI 需要的展示状态，缺失时取中性默认值；演示数据见 `store::mock`。
#[derive(Debug, Clone, Default)]
pub struct ChatItem {
    // —— 旧字段：TDLib 直出 ——
    pub id: i64,
    pub title: String,
    pub last_message: String,
    pub unread: i32,
    /// 未读 @ 提及 / 回复数（TDLib `chat.unread_mention_count`）。
    ///
    /// 与 `unread` 独立：即使消息总数已读，未读提及仍可能需要醒目标记。
    pub unread_mention_count: i32,
    /// 含未读回应的消息数（TDLib `chat.unread_reaction_count`）。
    pub unread_reaction_count: i32,
    /// TDLib `is_marked_as_unread`：手动标记未读（与 unread_count 独立）。
    pub marked_as_unread: bool,
    pub has_position_source: bool,
    /// 位置来源是公共服务通知（PSA）。
    pub is_public_service_announcement: bool,
    /// 位置来源是 MTProto 代理。
    pub is_mtproto_proxy: bool,
    pub order: i64,
    pub is_forum: bool,
    /// `chat.view_as_topics`：论坛群是否把话题展开在对话列表里（list 布局）。
    /// 字段缺失时是 `None`（兼容版本不下发），按「不是 list 布局」处理。
    pub view_as_topics: Option<bool>,
    // —— 新增：列表 UI 展示状态 ——
    pub kind: ChatKind,
    /// 私聊对方账号已注销（头像显示通用用户图标，标题显示「已注销账户」）。
    pub deleted: bool,
    /// `chat.block_list` 是主屏蔽列表（`blockListMain`）：私聊 / 机器人的底栏
    /// 显示「取消屏蔽」胶囊，不再画输入框。
    pub blocked: bool,
    pub verified: bool, // 蓝 V
    pub muted: bool,    // 静音
    pub pinned: bool,   // 置顶
    pub online: bool,   // 私聊在线
    pub scam: bool,     // 骗子图标
    pub fake: bool,     // 虚假图标
    /// `updateChatOnlineMemberCount.online_member_count`：当前在线成员数（0 = 未知）。
    /// 群 / 频道页头副标题在 > 1 时追加「, N online」。
    pub online_member_count: i32,
    /// 机构认证自定义 emoji id（`verification_status`；有值时名称左侧画 emoji 替代蓝 V）
    pub verification_icon: Option<i64>,
    /// 会话自身的 emoji 状态（超级群 / 频道取 chat.emoji_status；私聊由
    /// ChatStore::apply_user 用对方的 user.emoji_status 覆盖）：名称后的自定义 emoji。
    pub emoji_status: Option<i64>,
    /// 私聊对方是 Telegram Premium 会员（没有 emoji 状态时名称后画星标）。
    pub premium: bool,
    /// 超级群是频道私信群（supergroup.is_direct_messages_group）：名称后画 DIRECT 标。
    pub is_direct_messages_group: bool,
    /// 超级群元信息（认证 / 论坛 / 频道私信标）是否已回填到这一行。
    ///
    /// 仅用于列表补全的去重：会话重新插入时随结构体重置为 false，
    /// 下一帧 `chat_meta_bootstrap` 会在缓存已有时再回填一次。
    pub supergroup_meta_applied: bool,
    /// `chatTypeSupergroup.supergroup_id`（频道 / 超级群；资料页认证标识要它去 `getSupergroup`）
    pub supergroup_id: Option<i64>,
    /// `chatTypeBasicGroup.basic_group_id`（普通群的 full info 用）
    pub basic_group_id: Option<i64>,
    /// `chatTypeSecret.secret_chat_id`（秘密聊天资料页密钥 / 自动删除用）
    pub secret_chat_id: Option<i32>,
    /// 秘密聊天加密状态（`secretChat.state`；None = 未知 / 非秘密聊天，按可用处理）。
    ///
    /// 底栏状态条（Pending / Closed 顶掉输入条）的唯一数据来源，由
    /// `app::updates` 的 `secretChat` / `updateSecretChat` 分支写入。
    pub secret_chat_state: SecretChatState,
    /// `secretChat.is_outbound`：Pending 时用哪句文案取决于谁发起了这条秘密聊天。
    pub secret_chat_is_outbound: bool,
    /// 超级群是否有公开用户名；None 表示尚未拉取 supergroup。
    pub is_public: Option<bool>,
    /// TDLib 删除能力标记（菜单确认与后续撤销选项使用）。
    pub can_be_deleted_only_for_self: bool,
    pub can_be_deleted_for_all_users: bool,
    /// `chat.message_auto_delete_time`（秒；秘密聊天自动删除展示）
    pub message_auto_delete_time: u32,
    pub time_text: String, // 右上角时间："14:32" / "昨天" / "周一" / "11/12"
    pub sender: Option<String>, // 群组最后一条消息的发送者名
    /// 最后一条消息发送者的头像照片（群组预览的迷你头像用；从 users 表带入）。
    pub sender_photo: Option<AvatarPhoto>,
    /// 最后一条消息发送者的头像底色；None = 跟随会话 accent。
    pub sender_accent: Option<u8>,
    pub outgoing: bool, // 最后一条是自己发的（"你：" 前缀）
    pub draft: Option<String>,
    pub typing: bool,
    /// 最后一条媒体消息的缩略图（列表预览左侧 18pt 小图）。
    pub last_media_thumb: Option<AvatarPhoto>,
    /// 最后一条媒体消息带 `has_spoiler`：列表也要盖剧透遮罩。
    pub last_media_spoiler: bool,
    /// `last_message` 里剧透文本的 UTF-8 byte 区间（UTF-16 实体偏移已换算）。
    pub last_text_spoilers: Vec<(usize, usize)>,
    /// `last_message` 里要画成 custom emoji 贴图的 UTF-8 byte 区间与对应 id。
    pub last_text_custom_emojis: Vec<(usize, usize, i64)>,
    /// 头像渐变下标：TDLib `profile_accent_color_id` / `accent_color_id` 映射
    /// （`avatar_accent_index`；无效时按标题哈希）。
    pub accent: u8,
    /// 回复头 / 链接预览底纹的自定义 emoji id（`background_custom_emoji_id`；0 → None）。
    pub background_emoji: Option<i64>,
    /// 资料页背景平铺的 custom emoji id（`profile_background_custom_emoji_id`；0 → None）。
    pub profile_background_emoji: Option<i64>,
    /// `chat.has_protected_content`（私聊「保护内容」菜单项的当前状态）。
    pub has_protected_content: bool,
    /// chat.is_translatable：官方翻译 / 全部翻译栏是否有意义（TDLib 字段，未解析时 false）。
    pub is_translatable: bool,
    /// chat.can_be_reported：会话能否被举报（资料页「举报」入口的唯一判定依据，见 V1）。
    ///
    /// 官方语义：只有从聊天操作条、`chat.can_be_reported` 或
    /// `messageProperties.can_report_chat` 三处之一才允许发 reportChat。
    pub can_be_reported: bool,
    pub media: Option<MediaKind>,
    pub folder_tags: Vec<String>, // 预留，为空即可
    pub archived: bool,           // 已归档（chatListArchive 位置）
    /// 所属聊天文件夹 id（TDLib `chatListFolder` 位置，order > 0 才算）。
    /// 真实模式的顶部「分组文件夹」按它过滤；用户没建文件夹时为空。
    pub folder_ids: Vec<i32>,
    /// 每个聊天文件夹 list 自己的 `order` / `is_pinned`（TDLib 各 list 独立编号）。
    /// 按 `folder_id` 升序去重保存；分组栏的排序与图钉只看这里，主列表不受影响。
    pub folder_positions: Vec<FolderPosition>,
    /// 是否在 TDLib `chatListMain` 里（`positions` 中存在 `chatListMain` 且 order != 0）。
    ///
    /// 「全部对话」只展示这一批：只归档 / 只在某个分组 / 已从列表删除但还残留在
    /// 本地库的会话都不属于主列表，不能算进列表和未读计数（它们的 `order` 保持 0）。
    pub in_main: bool,
    /// 私聊对方 user id（群组/频道为 None）；在线状态与资料页靠它关联 users 表。
    pub user_id: Option<i64>,
    /// 最后一条消息时间（Unix 秒）；列表右侧时间由 UI 按它格式化。
    pub last_message_date: i64,
    /// 最后一条消息 id；从会话列表标记已读时传给 `viewMessages`。
    pub last_message_id: i64,
    /// 最后一条消息发送者 user id（群组预览显示发送者名用）。
    pub last_sender_id: i64,
    /// 最后一条消息的发送者会话 id（以频道 / 群组身份发送时非 0）。
    pub last_sender_chat_id: i64,
    /// 最后一条消息是服务消息时保留原始 content，供列表预览生成可读文案。
    pub last_service: Option<crate::store::message::ServiceMsg>,
    /// 服务消息里被加 / 被移除的成员名（`messageChatAddMembers` 等）。
    ///
    /// 列表预览与消息气泡一样要用真实名字，而不是「某位成员」；`users` 表在
    /// `updateChatLastMessage` 到达时就能查到，直接在写入时解好。
    pub last_service_member_names: Vec<String>,
    /// 私聊对方的状态文案（在线 / 最近在线…），由 updateUser 填充。
    pub status_text: String,
    /// 会话正在使用的背景 id（`chat.background.background.id`；没有背景 = 0）。
    ///
    /// 「为此聊天设置了新壁纸」服务消息卡片的按钮靠它判定「查看壁纸 / 移除」
    /// （`store::chat_background::WallpaperButton::resolve`）。
    pub background_id: i64,
    /// 会话自定义背景的完整 `chatBackground`（`chat.background`；None = 未设置）。
    ///
    /// 当前会话的聊天区据此绘制会话壁纸；未设置时回退全局壁纸。
    /// `updateChatBackground` 与 chat 快照（updateNewChat / getChat）都写这里。
    pub background: Option<crate::store::chat_background::ChatBackgroundView>,
    /// 头像照片：私聊取对方 `user.profile_photo`，群组/频道取 `chat.photo`。
    pub photo: Option<AvatarPhoto>,
    /// `chat.permissions.can_change_info`：普通成员的默认「可改群 / 频道资料」权限。
    ///
    /// 资料页「编辑群信息」入口的唯一数据来源（`ProfileData::can_edit_chat_info`
    /// 的 Member / Restricted 分支）。
    /// 管理员 / 创建者不看这个位。
    pub can_change_info: bool,
    /// `chat.message_sender_id`：当前选中的发送身份（群内以频道身份发送 / 以个人账号发送）。
    ///
    /// None = TDLib 没给（用户不能改发送身份，或是不可切换的私聊）；UI 只在 Some 时才画
    /// 输入区的身份选择器（见 message::sender_picker）。
    pub message_sender_id: Option<MessageSenderId>,
    /// `chat.permissions`：非管理员的默认成员权限。
    ///
    /// 输入条附件菜单「能不能发图片 / 文件 / 音乐 / 投票 / 名片」全部读这里，
    /// 判定函数在 `store::permissions`（对应）；
    /// 管理员 / 创建者绕过它，由 `MemberStatus` 决定。
    pub permissions: crate::store::permissions::ChatPermissions,
    /// `chat.available_reactions`：频道可限定「只能用这几个 emoji」，群通常不限定。
    ///
    /// 回应栏与选择器都读它做收敛（`ChatReactions::allows`）。
    pub available_reactions: crate::store::permissions::ChatReactions,
    /// `chat.action_bar`：TDLib 下发的会话操作栏能力信号。
    ///
    /// 陌生人会话顶部「添加联系人 / 屏蔽用户」与账号信息卡的唯一显示依据。
    pub action_bar: ChatActionBarInfo,
}

impl ChatItem {
    /// 会话正在使用的背景 id（没有背景 = 0）。
    ///
    /// 「为此聊天设置了新壁纸」的卡片按钮语义使用；背景本身见 [`Self::background`]。
    pub fn background_id(&self) -> i64 {
        self.background_id
    }

    /// 会话列表 / 顶栏头像是否显示在线绿点。
    ///
    /// 只有用户实体的私聊 / 私密聊天才可能在线，且对象不能是已注销账号；
    /// 群组 / 频道 / bot / 收藏即使 `online` 被误置也不画（`ChatKind::allows_online_dot`）。
    /// `online` 本身在 [UserInfo] 解析阶段已按账号类型门控（bot / 服务账号恒为 false）。
    pub fn shows_online_dot(&self) -> bool {
        self.online && !self.deleted && self.kind.allows_online_dot()
    }

    /// 会话是否按「话题模式群组」展示。
    ///
    /// 两个来源缺一不可：view_as_topics（list 布局，chat 对象自带）与
    /// supergroup.is_forum（tabs / sidebar 布局，要等 getSupergroup 回包）。
    /// 话题头像圆角与「话题模式头像跟随头像圆角」设置都看它。
    pub fn is_forum_group(&self) -> bool {
        self.is_forum || self.view_as_topics == Some(true)
    }

    /// 某个聊天文件夹 list 的位置（`order` / `is_pinned`）；不在该 list 里时为 None。
    pub fn folder_position(&self, folder_id: i32) -> Option<FolderPosition> {
        self.folder_positions
            .iter()
            .copied()
            .find(|position| position.folder_id == folder_id)
    }

    /// 是否在某个聊天文件夹 list 里置顶。
    ///
    /// 置顶按 list 独立：在主列表置顶不代表在分组里置顶（反之亦然），
    /// 所以分组里的图钉只能看该分组自己的位置。
    pub fn is_pinned_in_folder(&self, folder_id: i32) -> bool {
        self.folder_position(folder_id)
            .is_some_and(|position| position.pinned)
    }

    /// 写入某个聊天文件夹 list 的位置；`order == 0` 表示会话被移出该 list。
    ///
    /// 只会改这个 list 的 `order` / `is_pinned` 与归属，绝不碰主列表的
    /// `order` / `pinned` / `archived`。
    pub fn set_folder_position(&mut self, folder_id: i32, order: i64, pinned: bool) {
        if folder_id == 0 {
            return;
        }
        if order <= 0 {
            self.folder_ids.retain(|id| *id != folder_id);
            self.folder_positions
                .retain(|position| position.folder_id != folder_id);
            return;
        }
        if !self.folder_ids.contains(&folder_id) {
            self.folder_ids.push(folder_id);
            self.folder_ids.sort_unstable();
        }
        match self
            .folder_positions
            .iter_mut()
            .find(|position| position.folder_id == folder_id)
        {
            Some(position) => {
                position.order = order;
                position.pinned = pinned;
            }
            None => {
                self.folder_positions.push(FolderPosition {
                    folder_id,
                    order,
                    pinned,
                });
                self.folder_positions
                    .sort_unstable_by_key(|position| position.folder_id);
            }
        }
    }

    /// 只改某个文件夹 list 内的置顶状态（本地乐观更新用，保留该 list 的 order）。
    pub fn set_folder_pinned(&mut self, folder_id: i32, pinned: bool) {
        if let Some(position) = self
            .folder_positions
            .iter_mut()
            .find(|position| position.folder_id == folder_id)
        {
            position.pinned = pinned;
        }
    }
}

/// 联系人列表的一行（TDLib `getContacts` + 示例数据都会填充）。
#[derive(Debug, Clone, Default)]
pub struct ContactItem {
    /// 用户 id（TDLib `user.id`）。
    pub id: i64,
    /// 账号已注销 / 空账户（`userTypeDeleted` / `userTypeUnknown`）：头像画幽灵图标。
    pub deleted: bool,
    /// 展示名（通讯录姓名或备注名）。
    pub name: String,
    /// @username；没有用户名时为 `None`。
    pub username: Option<String>,
    /// 头像配色序号 0..7，与 `ChatItem::accent` 共用一套色板。
    pub accent: u8,
    /// 是否在线（列表头像右下角的在线点）。
    pub online: bool,
    /// 双向联系人：对方也把你加进了通讯录（TDLib `user.is_mutual_contact`）。
    ///
    /// 联系人行右侧「互为联系人」指示器的唯一来源。
    pub is_mutual_contact: bool,
    /// 状态文案："在线" / "最近在线 2 小时前" / "离线"。
    pub status: String,
    /// 头像照片（`profile_photo`）。
    pub photo: Option<AvatarPhoto>,
}

/// 按钮标签的一段。
///
/// `richTextButton` 的标签是 `RichText`（只允许 `richTexts` / `richTextPlain` /
/// `richTextCustomEmoji`），所以按钮里可能混排**自定义 emoji 实体**。拍平成
/// `text` 会把实体退化成 `alternative_text` 的字形，因此这里保留分段结构，
/// 由 UI 层画真实贴图（未缓存画骨架）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ButtonLabel {
    /// 一段纯文本。
    Text(String),
    /// 自定义 emoji 实体（`custom_emoji_id`）。
    CustomEmoji { id: i64, alt: String },
}

/// TDLib inlineKeyboardButton 的完整动作数据。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InlineKeyboardButton {
    pub text: String,
    /// 标签的分段结构（见 [ButtonLabel]）；`text` 是它的纯文本投影。
    pub label: Vec<ButtonLabel>,
    /// `icon_custom_emoji_id`：按钮前置的自定义 emoji 图标；0 = 没有。
    pub icon_custom_emoji_id: i64,
    /// inlineKeyboardButtonType*；未知类型也保留，便于明确提示。
    pub kind: String,
    pub url: Option<String>,
    /// callbackQueryPayloadData.data；tdjson bytes 的 base64 字符串原样传递。
    pub callback_data: Option<String>,
    pub user_id: i64,
    pub copy_text: Option<String>,
    /// buttonStylePrimary / Danger / Success / Link；空 = 默认。
    pub style: String,
}

/// 频道帖子的评论信息（TDLib `message.interaction_info.reply_info`）。
///
/// 评论条 / 评论线程入口只认 `is_channel_post && reply_info.is_some()`。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReplyInfoView {
    pub reply_count: i32,
    /// 最近评论者：用户为正数，群组 / 频道身份为负数（与 `MessageView.sender_id` 同一约定）。
    pub recent_repliers: Vec<i64>,
    /// 线程里最新一条消息 id；与已读边界比较判断未读评论。
    pub last_message_id: i64,
    pub last_read_inbox_message_id: i64,
    pub last_read_outbox_message_id: i64,
}

impl ReplyInfoView {
    /// TDLib 的「评论数未知」：`reply_count < 0`（实际 `updateMessageInteractionInfo`
    /// 会从 `24 comments` 变成 `-1 replies`，日志见 `MessageReplyInfo.cpp`）。
    pub fn count_unknown(&self) -> bool {
        self.reply_count < 0
    }

    /// 用一条后到的交互更新合并到已有评论信息。
    ///
    /// TDLib 的 `updateMessageInteractionInfo` 可能只带浏览数、把 `reply_count`
    /// 打成 -1（未知）：直接用会把已知的「N 条评论」清成「留言」（实际使用 1 秒内
    /// 闪变）。规则：新计数未知时保留旧计数（旧计数也没有就仍是未知），其余字段
    /// （最近评论者 / 已读边界 / 最新回复 id）按新值走。
    pub fn merged_with(&self, newer: &Self) -> Self {
        let reply_count = if newer.count_unknown() {
            self.reply_count
        } else {
            newer.reply_count
        };
        let recent_repliers = if newer.recent_repliers.is_empty() {
            self.recent_repliers.clone()
        } else {
            newer.recent_repliers.clone()
        };
        Self {
            reply_count,
            recent_repliers,
            last_message_id: newer.last_message_id,
            last_read_inbox_message_id: newer.last_read_inbox_message_id,
            last_read_outbox_message_id: newer.last_read_outbox_message_id,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct MessageView {
    pub id: i64,
    pub outgoing: bool,
    pub sender: String,
    /// 发送者 id：用户为正数，群组 / 频道身份为负数。
    pub sender_id: i64,
    /// 发送者是否为 `messageSenderChat`（群组 / 频道身份）。
    pub sender_chat: bool,
    /// TDLib `message.sender_tag`：超级群普通成员发送消息时的成员标签。
    pub sender_tag: String,
    /// 已按当前群管理员 / 普通群成员信息解析出的右上角标签；`None` = 不显示。
    pub member_tag: Option<super::member_tags::MemberTag>,
    /// 群组关联频道自动同步消息：发送者与转发来源是同一个频道。
    pub linked_channel: bool,
    /// 纯文本摘要（会话列表预览使用这段文本）
    pub text: String,
    /// 完整 reply_markup 内联键盘，保留行结构；消息气泡与置顶胶囊共用。
    pub inline_keyboard: Vec<Vec<InlineKeyboardButton>>,
    /// 兼容旧调用方的顶栏单按钮文案；仅一个非空按钮时有值。
    pub inline_keyboard_button: Option<String>,
    /// 原始定时状态；管理页据此区分指定时间 / 上线时发送。
    pub scheduling_state: Option<Value>,
    pub date: i64,
    /// 消息内容（13 个变体，见 store::message::MessageContent）
    pub content: MessageContent,
    /// 是否为仅特定接收者可见的 ephemeral 消息：`receiver_id` 非空或带 `ephemeral_content`。
    pub ephemeral: bool,
    /// TDLib `message.receiver_id` 非空：消息本身是 ephemeral 消息（区别于普通消息挂载的覆盖）。
    pub has_ephemeral_receiver: bool,
    /// 收到 ephemeral 消息的用户 id（发出的命令 / 回复里是接收机器人）。
    pub ephemeral_receiver_user_id: i64,
    /// 接收者展示标签（优先 `@username`），发出消息的仅对谁可见提示用。
    pub ephemeral_receiver_label: Option<String>,
    /// `ephemeral_content` 覆盖前的底层正文；None = 当前没有 ephemeral 覆盖。
    pub base_content: Option<MessageContent>,
    /// 覆盖前的底层摘要文本，清除覆盖时恢复。
    pub base_text: Option<String>,
    /// 覆盖前的底层内联键盘，清除覆盖时恢复。
    pub base_inline_keyboard: Option<Vec<Vec<InlineKeyboardButton>>>,
    /// 覆盖前的底层顶栏单按钮文案，清除覆盖时恢复。
    pub base_inline_keyboard_button: Option<String>,
    pub read: bool,
    pub sending: SendingState,
    pub views: i32,
    pub signature: Option<String>,
    pub scheduled: bool,
    pub edited: bool,
    /// 最后编辑时间（Unix 秒；0 = 未编辑）。
    ///
    /// 右键菜单顶部的「已编辑于 …」信息行用它：今天 / 昨天 / 具体日期时间三档。
    /// `edited` 仍是布尔快照，两者同源。
    pub edit_date: i64,
    /// 相册 / 文件相册分组 id（0 = 单条）
    pub album_id: i64,
    /// 消息所属话题（TDLib `message.topic_id`）；None = 无话题或评论线程 / 收藏夹话题。
    pub topic_id: Option<super::topics::TopicId>,
    /// 引用预览；None = 被引用消息还没加载（App 拿到后按 [MessageView::reply_to_id] 补上）。
    pub reply_to: Option<ReplyPreview>,
    /// 被引用消息的 id（0 = 没有引用）：引用预览的正文/发送者要在已加载的消息里查，
    /// TDLib 的 `messageReplyToMessage` 只给 id。
    pub reply_to_id: i64,
    pub forward: Option<ForwardInfo>,
    /// 转发来源的会话 id（0 = 非群聊/频道来源）：来源标题要按它查会话列表补。
    pub forward_chat_id: i64,
    /// 转发来源的用户 id（0 = 非用户来源）：收藏夹里转发的消息按它取原作者头像，
    /// 不能用消息本身的 sender_id（那是转发者自己）。
    pub forward_user_id: i64,
    pub reactions: Vec<Reaction>,
    /// TDLib `message.contains_unread_mention`：当前用户在这条消息里被 @ 提及或回复，且尚未读。
    pub contains_unread_mention: bool,
    /// TDLib `message.unread_reactions`：这条消息上尚未读的回应（含发起者）。
    ///
    /// 与 `reactions` 分开保存：后者是完整公开回应列表，这里是尚未清除的提醒，
    /// 两者可能因为频道匿名回应 / 多端同步而暂时不一致。
    pub unread_reactions: Vec<Reaction>,
    /// 这些「回应」其实是话题标签（TDLib `messageReactions.are_tags`）。
    ///
    /// 标签模式下换一套完全不同的外观（`ReactionTag`：右侧带旗形尖端的
    /// 路径形状、无选中态填充），不能当普通回应的药丸画。
    pub reactions_are_tags: bool,
    /// 头像配色序号 0..7，与 ChatItem::accent 同一套色板
    pub accent: u8,
    /// 发送者回复头 / 链接预览底纹的自定义 emoji id；App 从 users / chats 元信息回填。
    pub background_emoji: Option<i64>,
    pub channel_post: bool,
    /// egui 兼容贴纸源；新版 UI 应优先读取 MessageContent::Sticker。
    pub sticker: Option<StickerSource>,
    /// 发送者头像照片（从 users 表带入），消息行左侧头像用。
    pub sender_photo: Option<AvatarPhoto>,
    /// 发送者账号已注销：消息行头像改画通用用户图标。
    pub sender_deleted: bool,
    /// 消息特效 id（TDLib `effect_id`，可能是数字字符串；0 = 无特效）。
    /// 目前只做解析留档，气泡渲染还没用上。
    pub effect_id: i64,
    /// 通过哪个内联机器人发出的（TDLib `message.via_bot_user_id`；0 = 不是内联机器人）。
    ///
    /// Mini App 内联按钮的 `openWebApp.bot_user_id` 需要它：群组里消息的发送者可能
    /// 不是机器人，真正提供 Web App 的是 via bot。
    pub via_bot_user_id: i64,
    /// via bot 的当前活跃用户名（App 从 users 表补），不含 `@`。
    pub via_bot_username: Option<String>,
    /// 使用 guest bot 发消息的调用者（用户为正 / 频道为负），0 = 非 guest bot 消息。
    pub guest_bot_caller_id: i64,
    /// guest bot 调用者短名（用户取 first name，频道取标题）。
    pub guest_bot_caller: Option<String>,
    /// guest bot 发送者短名（用户取 first name，频道取标题）。
    pub guest_bot_sender: Option<String>,
    /// 可做 AI 摘要的语言标签（TDLib `summary_language_code`）。
    /// 空 = 服务端不提供摘要（消息太短 / 自己发出的 / 不支持的语言）。
    pub summary_language_code: String,
    /// 新到达的生成内容尚未播放；历史消息为 false，避免重新进入会话时重播结果动画。
    pub generated_content_unread: bool,
    /// 频道帖子的评论区信息：存在即表示帖子已关联讨论组（评论条入口）。
    pub reply_info: Option<ReplyInfoView>,
}

/// egui 兼容贴纸动画来源：本地 .tgs / TDLib 已落盘文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StickerSource {
    pub path: PathBuf,
    pub emoji: Option<String>,
}

/// TDLib 的 tdjson 会把超出 JS 安全整数范围的 int64 序列化成字符串
/// （例如 `chatPosition.order` 的 `"7711250155152027538"`），
/// 这里两种形态都接受，避免排序值全部退化成 0 导致列表空。
pub fn int_of(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.parse::<i64>().ok(),
        _ => None,
    }
}

/// 按 key 取 int64（兼容数字 / 字符串两种序列化）。
pub fn int_field(value: &Value, key: &str) -> Option<i64> {
    value.get(key).and_then(int_of)
}

/// 按 JSON pointer 取 int64（兼容数字 / 字符串两种序列化）。
pub fn int_at(value: &Value, pointer: &str) -> Option<i64> {
    value.pointer(pointer).and_then(int_of)
}

fn str_field(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// TDLib 聊天文件夹（`updateChatFolders.chat_folders` 里的一项）的展示信息。
///
/// 真实的聊天文件夹完全由 TDLib 下发（每个 list 的 order 独立编号）：
/// 用户没建文件夹时这个列表为空，顶部「分组文件夹」就不该出现。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TdFolder {
    pub id: i32,
    /// `chatFolderName.text.text`（用户起的名字；为空时退回「文件夹」）。
    pub name: String,
    /// `chatFolderIcon.name`（TDLib 内置图标名，如 "All" / "Unread" / "Custom"）。
    pub icon_name: String,
}

/// 解析 `chatFolderInfo`；没有 id 的条目丢掉（id 0 不是合法文件夹）。
/// JSON 兼容路径（当前唯一入站实现）。
fn td_folder_from_json_legacy(value: &Value) -> Option<TdFolder> {
    let id = value.get("id").and_then(int_of)? as i32;
    if id == 0 {
        return None;
    }
    let name = value
        .pointer("/name/text/text")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        // 数据层保持中文原文；渲染处（会话列表 / 文件夹栏）按 tr_owned 翻译。
        .unwrap_or("文件夹")
        .to_owned();
    let icon_name = value
        .pointer("/icon/name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    Some(TdFolder {
        id,
        name,
        icon_name,
    })
}

/// chat 对象的强调色下标（JSON 兼容路径 路径）：`profile_accent_color_id` 优先。
fn chat_accent_from_json(chat: &Value) -> u8 {
    let accent_id = |key: &str| {
        int_field(chat, key)
            .map(|id| id.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
            .unwrap_or(-1)
    };
    avatar_accent_index(
        accent_id("profile_accent_color_id"),
        accent_id("accent_color_id"),
        &str_field(chat, "title"),
    )
}

/// 从 TDLib `chat` 对象抽出列表项。
/// JSON 兼容路径（当前唯一入站实现）。
fn chat_from_json_legacy(chat: &Value) -> Option<ChatItem> {
    let id = chat.get("id")?.as_i64()?;
    let last = chat
        .get("last_message")
        .filter(|message| !message.is_null());
    // 会话列表最后一条消息若带仅自己可见的覆盖正文，预览也显示覆盖正文而不是底层消息。
    let content = last.and_then(|message| {
        message
            .get("ephemeral_content")
            .filter(|value| value.is_object())
            .and_then(|ephemeral| ephemeral.get("content"))
            .or_else(|| message.get("content"))
    });
    let preview = content.map(chat_preview_parts).unwrap_or_default();
    let positions = chat_positions_legacy(chat);
    let (has_position_source, is_public_service_announcement, is_mtproto_proxy) =
        chat_source_flags_legacy(chat);
    let user_id = chat.pointer("/type/user_id").and_then(Value::as_i64);
    let verification = VerificationStatus::from_chat_json(chat);
    let mut item = ChatItem {
        // —— 旧字段 ——
        id,
        title: str_field(chat, "title"),
        last_message: preview.text,
        unread: chat
            .get("unread_count")
            .and_then(Value::as_i64)
            .unwrap_or(0) as i32,
        unread_mention_count: chat
            .get("unread_mention_count")
            .and_then(int_of)
            .unwrap_or(0)
            .max(0) as i32,
        unread_reaction_count: chat
            .get("unread_reaction_count")
            .and_then(int_of)
            .unwrap_or(0)
            .max(0) as i32,
        marked_as_unread: chat
            .get("is_marked_as_unread")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        has_position_source,
        is_public_service_announcement,
        is_mtproto_proxy,
        order: positions.order,
        is_forum: chat
            .get("is_forum")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        view_as_topics: chat.get("view_as_topics").and_then(Value::as_bool),
        // —— 列表 UI 字段：TDLib 没给就取中性默认 ——
        kind: chat_kind_from_json_legacy(chat),
        deleted: false,
        blocked: block_list_is_main(chat.get("block_list")),
        verified: verification.is_verified,
        muted: chat
            .pointer("/notification_settings/mute_for")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            > 0,
        pinned: positions.pinned,
        online: false,
        online_member_count: 0,
        scam: verification.is_scam,
        fake: verification.is_fake,
        verification_icon: verification.custom_icon_emoji_id,
        // 超级群 / 频道自己的 emoji 状态（setChatEmojiStatus 设置的连续表情）；
        // 私聊这里通常是 null，由 apply_user 用对方的 user.emoji_status 补。
        emoji_status: emoji_status_custom_id(chat.get("emoji_status")),
        premium: false,
        is_direct_messages_group: false,
        supergroup_meta_applied: false,
        supergroup_id: chat.pointer("/type/supergroup_id").and_then(int_of),
        basic_group_id: chat.pointer("/type/basic_group_id").and_then(int_of),
        secret_chat_id: chat
            .pointer("/type/secret_chat_id")
            .and_then(int_of)
            .map(|id| id as i32),
        // chat 对象不带加密状态：由 getSecretChat 回包 / updateSecretChat 回填
        // （ChatStore 按 secret chat id 缓存，插入会话时就应用，见 insert_with_users）。
        secret_chat_state: SecretChatState::None,
        secret_chat_is_outbound: false,
        is_public: None,
        can_be_deleted_only_for_self: chat
            .get("can_be_deleted_only_for_self")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        can_be_deleted_for_all_users: chat
            .get("can_be_deleted_for_all_users")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        message_auto_delete_time: chat
            .get("message_auto_delete_time")
            .and_then(int_of)
            .unwrap_or(0)
            .max(0) as u32,
        time_text: String::new(), // 时间文案由 UI 按消息时间格式化
        sender: None,             // 发送者名依赖 users 表，消息解析里再补
        sender_photo: None,       // 同上：补发送者资料时由 ChatStore 填入
        sender_accent: None,
        outgoing: chat
            .pointer("/last_message/is_outgoing")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        draft: crate::store::draft::draft_text_preview(chat.get("draft_message")),
        typing: false,
        last_media_thumb: preview.thumb,
        last_media_spoiler: preview.media_spoiler,
        last_text_spoilers: preview.text_spoilers,
        last_text_custom_emojis: preview.custom_emojis,
        // avatarColorId：TDLib 强调色优先（profile_* 优先），都没有才按标题哈希。
        accent: chat_accent_from_json(chat),
        background_emoji: int_field(chat, "background_custom_emoji_id")
            .filter(|emoji_id| *emoji_id > 0),
        profile_background_emoji: int_field(chat, "profile_background_custom_emoji_id")
            .filter(|emoji_id| *emoji_id > 0),
        has_protected_content: chat
            .get("has_protected_content")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        media: preview.media,
        folder_tags: Vec::new(),
        archived: positions.archived,
        folder_ids: positions.folder_ids,
        folder_positions: Vec::new(),
        in_main: positions.in_main,
        user_id,
        last_message_date: chat
            .pointer("/last_message/date")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        last_message_id: last
            .and_then(|message| message.get("id"))
            .and_then(Value::as_i64)
            .unwrap_or(0),
        last_sender_id: last
            .and_then(|message| message.pointer("/sender_id/user_id"))
            .and_then(Value::as_i64)
            .unwrap_or(0),
        last_sender_chat_id: last
            .and_then(|message| message.pointer("/sender_id/chat_id"))
            .and_then(Value::as_i64)
            .unwrap_or(0),
        last_service: content.and_then(crate::store::message::service_msg_from_json),
        // 会话对象里的 last_message 不带 users 表：成员名在 ChatStore 写入 /
        // 补发送者资料时解析（与消息气泡共用一个函数）。
        last_service_member_names: Vec::new(),
        status_text: String::new(),
        // `chat.background` 是 may-be-null 的 `chatBackground`：保留完整背景供聊天区
        // 绘制，同时留 id 给「查看壁纸 / 移除」按钮判定。
        background_id: chat
            .pointer("/background/background/id")
            .and_then(int_of)
            .unwrap_or(0),
        background: chat
            .get("background")
            .filter(|background| !background.is_null())
            .and_then(crate::store::chat_background::ChatBackgroundView::from_chat_background),
        photo: chat
            .get("photo")
            .filter(|photo| !photo.is_null())
            .and_then(|photo| AvatarPhoto::from_json(photo, 160)),
        is_translatable: chat
            .get("is_translatable")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        can_be_reported: chat
            .get("can_be_reported")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        // 普通成员的默认权限（`chatPermissions` 里的一个位），不是「当前用户能不能改」
        // ——管理员 / 创建者的实际权限在 supergroup / basicGroup 的 status 上。
        can_change_info: chat
            .pointer("/permissions/can_change_info")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        permissions: crate::store::permissions::ChatPermissions::from_json(chat.get("permissions")),
        available_reactions: crate::store::permissions::ChatReactions::from_json(
            chat.get("available_reactions"),
        ),
        message_sender_id: chat
            .get("message_sender_id")
            .filter(|value| !value.is_null())
            .and_then(MessageSenderId::from_json),
        action_bar: ChatActionBarInfo::from_json(chat.get("action_bar")),
    };
    // 每个聊天文件夹 list 的位置按 TDLib 下发顺序落地（order == 0 = 移出该 list，
    // 同时把归属从 folder_ids 里摘掉），逻辑与 updateChatPosition 共用一套。
    for (folder_id, order, pinned) in positions.folders {
        item.set_folder_position(folder_id, order, pinned);
    }
    // 主列表成员但还没有位置（冷启动只拿到 chat_lists 时）：先给一个和 TDLib 同尺度
    // 的时间兜底值，列表才不会空；真实位置到达后会被覆盖。
    if item.in_main && item.order == 0 {
        item.order = fallback_order(item.last_message_date);
    }
    Some(item)
}

/// TDLib `chatPosition.order` 的时间尺度：实际等于 `last_message_date * 2^32`
/// （1796126881 → 7.71e18；置顶会话是更高的固定段 9.2e18）。
pub(crate) const ORDER_DATE_UNIT: i64 = 1 << 32;

/// 没有位置信息时按最后消息时间补一个**同尺度**的排序值。
///
/// 必须和 TDLib 用同一个单位才能混排：时间新的在前，且不会盖过任何真实位置
/// （置顶会话的 order 仍然更高）。没有消息时间时返回 0（不进列表索引）。
pub(crate) fn fallback_order(last_message_date: i64) -> i64 {
    last_message_date.max(0).saturating_mul(ORDER_DATE_UNIT)
}

/// 超级群是否至少有一个公开用户名。
/// JSON 兼容路径（当前唯一入站实现）。
fn supergroup_has_active_username_legacy(supergroup: &Value) -> bool {
    supergroup
        .pointer("/usernames/active_usernames")
        .and_then(Value::as_array)
        .is_some_and(|names| {
            names
                .iter()
                .any(|name| name.as_str().is_some_and(|name| !name.trim().is_empty()))
        })
}

/// `usernames` 对象 → `(active_usernames, collectible_usernames)`。
///
/// 统一去空白、去掉 `@` 前缀、去空、保序去重。用户 / 超级群共用。
pub(crate) fn usernames_from_json(value: &Value) -> (Vec<String>, Vec<String>) {
    let parse = |field: &str| -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let Some(names) = value
            .pointer(&format!("/usernames/{field}"))
            .and_then(Value::as_array)
        else {
            return out;
        };
        for name in names.iter().filter_map(Value::as_str) {
            let name = name.trim().trim_start_matches('@');
            if !name.is_empty() && !out.iter().any(|existing| existing == name) {
                out.push(name.to_owned());
            }
        }
        out
    };
    (parse("active_usernames"), parse("collectible_usernames"))
}

/// chat.positions.source → 菜单过滤用的来源标记。
/// JSON 兼容路径（当前唯一入站实现）。
fn chat_source_flags_legacy(chat: &Value) -> (bool, bool, bool) {
    let mut has_source = false;
    let mut is_psa = false;
    let mut is_proxy = false;
    let Some(positions) = chat.get("positions").and_then(Value::as_array) else {
        return (has_source, is_psa, is_proxy);
    };
    for position in positions {
        let Some(source) = position.get("source").filter(|source| !source.is_null()) else {
            continue;
        };
        has_source = true;
        match source.pointer("/@type").and_then(Value::as_str) {
            Some("chatSourcePublicServiceAnnouncement") => is_psa = true,
            Some("chatSourceMtprotoProxy") => is_proxy = true,
            _ => {}
        }
    }
    (has_source, is_psa, is_proxy)
}

/// `chat.positions` 的解析结果。
///
/// TDLib 每个 chat list（主列表 / 归档 / 每个聊天文件夹）的 `order` 与
/// `is_pinned` 都是独立编号：主列表 / 归档落 `order` / `pinned` / `archived`，
/// 聊天文件夹落 `folders`（再由 [ChatItem::set_folder_position] 合并），
/// 两边绝不互相覆盖。
#[derive(Debug, Default)]
struct ChatPositions {
    /// 主列表（或归档）排序值；order 越大越靠前。
    order: i64,
    pinned: bool,
    archived: bool,
    /// 是否属于 `chatListMain`（`positions` 的主列表项 order != 0，或 `chat_lists` 里列了它）。
    in_main: bool,
    /// 没有位置信息时来自 `chat_lists` 的归属（只有 id，没有 order）。
    folder_ids: Vec<i32>,
    /// `chatListFolder` 位置原始三元组（按 TDLib 下发顺序，`order == 0` = 移出该 list）。
    folders: Vec<(i32, i64, bool)>,
}

/// chat.positions → 主列表 / 归档 / 各聊天文件夹的位置。
///
/// JSON 兼容路径（当前唯一入站实现）。
fn chat_positions_legacy(chat: &Value) -> ChatPositions {
    let mut parsed = ChatPositions::default();
    let Some(positions) = chat.get("positions").and_then(Value::as_array) else {
        return chat_list_membership_legacy(chat);
    };
    if positions.is_empty() {
        // 新版本 TDLib 只用 `chat_lists` 表达归属，`positions` 常常是空数组；
        // 这里不能直接返回全 0，否则会话会被列表过滤掉。
        return chat_list_membership_legacy(chat);
    }
    // 主列表位置优先于归档（两者互斥，但同一 snapshots 里偶有残留）。
    let mut main_position: Option<(i64, bool)> = None;
    let mut archive_position: Option<(i64, bool)> = None;
    for position in positions {
        let list = position
            .pointer("/list/@type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let position_order = int_field(position, "order").unwrap_or(0);
        let is_pinned = position
            .get("is_pinned")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        match list {
            "chatListMain" => main_position = Some((position_order, is_pinned)),
            "chatListArchive" => archive_position = Some((position_order, is_pinned)),
            "chatListFolder" => {
                let folder_id = int_at(position, "/list/chat_folder_id").unwrap_or(0) as i32;
                if folder_id != 0 {
                    parsed.folders.push((folder_id, position_order, is_pinned));
                }
            }
            _ => {}
        }
    }
    if let Some((order, pinned)) = main_position.filter(|(order, _)| *order != 0) {
        parsed.order = order;
        parsed.pinned = pinned;
        parsed.in_main = true;
    } else if let Some((order, pinned)) = archive_position.filter(|(order, _)| *order != 0) {
        parsed.order = order;
        parsed.pinned = pinned;
        parsed.archived = true;
    }
    parsed
}

/// 没有位置信息时的归属兜底：`chat_lists` 判断主列表 / 归档 / 文件夹，
/// 排序值先用最后一条消息的时间（秒）顶上，等 `getChats` 的有序 id 到达后覆盖。
/// JSON 兼容路径（当前唯一入站实现）。
fn chat_list_membership_legacy(chat: &Value) -> ChatPositions {
    let mut parsed = ChatPositions::default();
    let mut in_main = false;
    if let Some(lists) = chat.get("chat_lists").and_then(Value::as_array) {
        for list in lists {
            match list
                .get("@type")
                .and_then(Value::as_str)
                .unwrap_or_default()
            {
                "chatListMain" => {
                    in_main = true;
                    parsed.in_main = true;
                }
                "chatListArchive" => parsed.archived = true,
                "chatListFolder" => {
                    let folder_id = int_field(list, "chat_folder_id").unwrap_or(0) as i32;
                    // 归属已知但排序值未知：只记归属，分组排序时按最后消息时间兜底。
                    if folder_id != 0 && !parsed.folder_ids.contains(&folder_id) {
                        parsed.folder_ids.push(folder_id);
                    }
                    parsed.folder_ids.sort_unstable();
                }
                _ => {}
            }
        }
    }
    if in_main {
        parsed.archived = false;
    }
    // 排序值保持 0：列表按最后消息时间排序，混用位置值会让新旧会话交错。
    parsed
}

/// 由 `chat.type` 推断会话种类；Bot/Saved 在 chat 对象里无法区分（要看 users 表），
/// 真实链路里先按私聊处理，演示数据由 `store::mock` 覆盖。
/// JSON 兼容路径（当前唯一入站实现）。
fn chat_kind_from_json_legacy(chat: &Value) -> ChatKind {
    let kind = chat
        .pointer("/type/@type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match kind {
        "chatTypeSecret" => ChatKind::Secret,
        "chatTypeBasicGroup" => ChatKind::Group,
        "chatTypeSupergroup" => {
            if chat
                .pointer("/type/is_channel")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                ChatKind::Channel
            } else {
                ChatKind::Group
            }
        }
        "chatTypePrivate" => ChatKind::Private,
        other => {
            let other = other.to_ascii_lowercase();
            if other.contains("secret") {
                ChatKind::Secret
            } else if other.contains("supergroup") || other.contains("group") {
                ChatKind::Group
            } else if other.contains("channel") {
                ChatKind::Channel
            } else if other.contains("bot") {
                ChatKind::Bot
            } else if other.contains("saved") {
                ChatKind::Saved
            } else {
                ChatKind::Private
            }
        }
    }
}

/// `block_list` 是否是主屏蔽列表（`blockListMain`）。
///
/// TDLib 的 `chat.block_list` / `updateChatBlockList.block_list` 为 null 表示不在
/// 任何屏蔽列表；`blockListStories` 只屏蔽动态，不影响会话底栏。
pub(crate) fn block_list_is_main(value: Option<&Value>) -> bool {
    value
        .and_then(|value| value.get("@type"))
        .and_then(Value::as_str)
        == Some("blockListMain")
}

/// 最后一条消息的媒体类型（列表右侧媒体预览用）。
/// JSON 兼容路径（当前唯一入站实现）。
fn media_kind_legacy(content: &Value) -> Option<MediaKind> {
    let kind = content
        .get("@type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match kind {
        "messagePhoto" => Some(MediaKind::Photo),
        "messageVideo" | "messageAnimation" => Some(MediaKind::Video),
        "messageSticker" => Some(MediaKind::Sticker),
        "messageVoiceNote" => Some(MediaKind::Voice),
        "messageAudio" | "messageDocument" => Some(MediaKind::File),
        "messageText" => content
            .pointer("/text/entities")
            .and_then(Value::as_array)
            .and_then(|entities| {
                entities
                    .iter()
                    .find(|entity| {
                        matches!(
                            entity.pointer("/type/@type").and_then(Value::as_str),
                            Some("textEntityTypeUrl") | Some("textEntityTypeTextUrl")
                        )
                    })
                    .map(|_| MediaKind::Link)
            }),
        _ => None,
    }
}

/// 会话列表预览的完整快照：正文、媒体种类、缩略图与剧透区间。
#[derive(Debug, Clone, Default)]
pub(crate) struct ChatPreviewParts {
    pub text: String,
    pub media: Option<MediaKind>,
    pub thumb: Option<AvatarPhoto>,
    pub media_spoiler: bool,
    pub text_spoilers: Vec<(usize, usize)>,
    pub custom_emojis: Vec<(usize, usize, i64)>,
}

/// 解析 `last_message.content` 为列表预览。
///
/// - 有 caption 的媒体优先显示 caption，没有才退回 `[视频]` 这类类型占位；
/// - 图片 / 视频 / 贴纸 / 文件有缩略图时左侧画缩略图，链接不画图标；
/// - 媒体 `has_spoiler` 与正文 `textEntityTypeSpoiler` 都保留给列表行画遮罩。
pub(crate) fn chat_preview_parts(content: &Value) -> ChatPreviewParts {
    let kind = content
        .get("@type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let media = media_kind(content);
    let text = preview_text(content, kind);
    let thumb = media
        .filter(|media| !matches!(media, MediaKind::Link | MediaKind::Sticker))
        .and_then(|_| super::message::media_thumbnail_of(content, kind, 64));
    let text_spoilers = preview_spoiler_ranges(content, kind, &text);
    let custom_emojis = preview_custom_emoji_ranges(content, kind, &text);
    ChatPreviewParts {
        text,
        media,
        thumb,
        media_spoiler: content_has_spoiler(content),
        text_spoilers,
        custom_emojis,
    }
}

/// 列表 / 置顶预览正文：媒体 caption 优先，其余沿用 [content_text]。
fn preview_text(content: &Value, kind: &str) -> String {
    if kind == "messageSticker" {
        let label = crate::i18n::tr_owned("own.legacy.sticker");
        return content
            .pointer("/sticker/emoji")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|emoji| !emoji.is_empty())
            .map(|emoji| format!("{emoji}{label}"))
            .unwrap_or(label);
    }
    if matches!(
        kind,
        "messagePhoto"
            | "messageVideo"
            | "messageAnimation"
            | "messageAudio"
            | "messageDocument"
            | "messageVoiceNote"
    ) {
        if let Some(caption) = content
            .pointer("/caption/text")
            .and_then(Value::as_str)
            .filter(|caption| !caption.trim().is_empty())
        {
            return caption.to_owned();
        }
    }
    content_text(content)
}

/// `messagePhoto` / `messageVideo` / `messageAnimation` 的 root `has_spoiler`，
/// 兼容旧解析路径里写进媒体子对象的同名字段。
fn content_has_spoiler(content: &Value) -> bool {
    [
        "/has_spoiler",
        "/photo/has_spoiler",
        "/video/has_spoiler",
        "/animation/has_spoiler",
    ]
    .iter()
    .any(|pointer| {
        content
            .pointer(pointer)
            .and_then(Value::as_bool)
            .unwrap_or(false)
    })
}

/// 预览正文里的 spoiler 实体 → UTF-8 byte 区间。
fn preview_spoiler_ranges(content: &Value, kind: &str, text: &str) -> Vec<(usize, usize)> {
    let Some(entities) = preview_formatted_entities(content, kind).and_then(Value::as_array) else {
        return Vec::new();
    };
    let offsets = utf16_byte_offsets(text);
    let mut ranges = Vec::new();
    for entity in entities {
        if entity.pointer("/type/@type").and_then(Value::as_str) != Some("textEntityTypeSpoiler") {
            continue;
        }
        let (Some(offset), Some(length)) = (
            entity.get("offset").and_then(Value::as_i64),
            entity.get("length").and_then(Value::as_i64),
        ) else {
            continue;
        };
        let start = offset.max(0) as usize;
        let end = offset.saturating_add(length).max(0) as usize;
        let (Some(&start_byte), Some(&end_byte)) = (offsets.get(start), offsets.get(end)) else {
            continue;
        };
        if start_byte < end_byte {
            ranges.push((start_byte, end_byte));
        }
    }
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in ranges {
        match merged.last_mut() {
            Some((_, last_end)) if start <= *last_end => *last_end = (*last_end).max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

/// 预览正文里 `textEntityTypeCustomEmoji` 实体 → `(UTF-8 byte 起点, 终点, id)`。
///
/// 只对真正来自 formattedText 的预览取实体：无 caption 的媒体正文是 `[视频]` 这类
/// 占位词，不能拿空 caption 的实体偏移去硬套。独立自定义 emoji 消息
/// （`messageAnimatedEmoji`）则整段 fallback 字符都由它的 sticker 贴图替换。
fn preview_custom_emoji_ranges(
    content: &Value,
    kind: &str,
    text: &str,
) -> Vec<(usize, usize, i64)> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    if let Some(entities) = preview_formatted_entities(content, kind)
        .and_then(Value::as_array)
        .filter(|_| preview_uses_formatted_text(content, kind, text))
    {
        let offsets = utf16_byte_offsets(text);
        for entity in entities {
            if entity.pointer("/type/@type").and_then(Value::as_str)
                != Some("textEntityTypeCustomEmoji")
            {
                continue;
            }
            let Some(id) = entity
                .pointer("/type/custom_emoji_id")
                .and_then(int_of)
                .or_else(|| entity.get("custom_emoji_id").and_then(int_of))
                .filter(|id| *id > 0)
            else {
                continue;
            };
            let (Some(offset), Some(length)) = (
                entity.get("offset").and_then(Value::as_i64),
                entity.get("length").and_then(Value::as_i64),
            ) else {
                continue;
            };
            let start = offset.max(0) as usize;
            let end = offset.saturating_add(length).max(0) as usize;
            let (Some(&start_byte), Some(&end_byte)) = (offsets.get(start), offsets.get(end))
            else {
                continue;
            };
            if start_byte < end_byte && end_byte <= text.len() {
                ranges.push((start_byte, end_byte, id));
            }
        }
    }
    if kind == "messageAnimatedEmoji"
        && ranges.is_empty()
        && content.get("emoji").and_then(Value::as_str) == Some(text)
    {
        if let Some(id) = int_at(content, "/animated_emoji/sticker/full_type/custom_emoji_id")
            .filter(|id| *id > 0)
        {
            ranges.push((0, text.len(), id));
        }
    }
    ranges.sort_unstable_by_key(|&(start, _, _)| start);
    ranges
}

fn preview_formatted_entities<'a>(content: &'a Value, kind: &str) -> Option<&'a Value> {
    if kind == "messageText" {
        return content.pointer("/text/entities");
    }
    if matches!(
        kind,
        "messagePhoto"
            | "messageVideo"
            | "messageAnimation"
            | "messageAudio"
            | "messageDocument"
            | "messageVoiceNote"
    ) {
        return content.pointer("/caption/entities");
    }
    None
}

fn preview_uses_formatted_text(content: &Value, kind: &str, text: &str) -> bool {
    if kind == "messageText" {
        return content.pointer("/text/text").and_then(Value::as_str) == Some(text);
    }
    content.pointer("/caption/text").and_then(Value::as_str) == Some(text)
}

/// TDLib 实体 offset / length 以 UTF-16 code unit 计；这里建 UTF-16 → byte 下标映射。
fn utf16_byte_offsets(text: &str) -> Vec<usize> {
    let units = text.encode_utf16().count();
    let mut offsets = vec![0usize; units + 1];
    let mut byte = 0usize;
    let mut unit = 0usize;
    for ch in text.chars() {
        offsets[unit] = byte;
        if ch.len_utf16() == 2 {
            offsets[unit + 1] = byte;
        }
        unit += ch.len_utf16();
        byte += ch.len_utf8();
        offsets[unit] = byte;
    }
    offsets
}

/// 正文摘要：气泡与列表预览共用。
/// JSON 兼容路径（当前唯一入站实现）。
fn content_text_legacy(content: &Value) -> String {
    let kind = content
        .get("@type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match kind {
        "messageText" => content
            .pointer("/text/text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        "messagePhoto" => crate::i18n::tr_owned("own.common.image").to_owned(),
        "messageVideo" => crate::i18n::tr_owned("own.legacy.video").to_owned(),
        "messageAnimation" => crate::i18n::tr_owned("own.legacy.gif").to_owned(),
        "messageSticker" => crate::i18n::tr_owned("own.legacy.sticker").to_owned(),
        // 骰子 / 飞镖 / 老虎机：列表预览只显示 emoji。
        "messageDice" => content
            .get("emoji")
            .and_then(Value::as_str)
            .filter(|emoji| !emoji.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| "🎲".to_owned()),
        // 整条消息就是一个自定义 emoji：会话列表预览直接用它的 emoji 字符。
        "messageAnimatedEmoji" => content
            .get("emoji")
            .and_then(Value::as_str)
            .filter(|emoji| !emoji.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| crate::i18n::tr_owned("own.legacy.sticker").to_owned()),
        "messageVoiceNote" => crate::i18n::tr_owned("own.legacy.voice_message").to_owned(),
        "messageAudio" => crate::i18n::tr_owned("own.legacy.audio").to_owned(),
        "messageDocument" => crate::i18n::tr_owned("own.legacy.file").to_owned(),
        "messageLocation" => crate::i18n::tr_owned("own.legacy.location").to_owned(),
        "messageContact" => crate::i18n::tr_owned("own.legacy.contact").to_owned(),
        "messagePoll" => crate::i18n::tr_owned("own.legacy.poll").to_owned(),
        "messageCall" => crate::i18n::tr_owned("own.legacy.call").to_owned(),
        "messageStory" => crate::i18n::tr_owned("own.legacy.story").to_owned(),
        "messagePaidMedia" => crate::i18n::tr_owned("own.appdata.media").to_owned(),
        "messageRichMessage" => rich_message_text(content),
        "messageChecklist" => checklist_preview_text(content),
        // 勾选 / 新增任务是服务消息：列表与置顶条只显示类型占位，
        // 动作文案由 `store::service_text` 生成。
        "messageChecklistTasksAdded" | "messageChecklistTasksDone" => {
            crate::i18n::tr_owned("own.legacy.checklist").to_owned()
        }
        "messageTonWalletTransfer" => crate::i18n::tr_owned("own.legacy.transfer").to_owned(),
        "" => String::new(),
        // 服务消息在列表里要显示动作文案；具体文案由 ChatStore 用发送者信息补全，
        // 这里先给中性占位，绝不能把 `messageXxx` 原始类型名直接暴露给用户。
        other if crate::store::message::is_service_type(other) => {
            crate::i18n::tr_owned("own.legacy.service_message")
        }
        other => format!("[{other}]"),
    }
}

/// 富文本消息（`messageRichMessage`）的纯文本摘要。
///
/// 清单（`messageChecklist`）的列表 / 置顶预览：`[清单] 标题`。
///
/// 清单没有正文，预览用「类型 + 标题」两段，标题为空时只留 `[清单]`。
/// 标题是 `formattedText`，这里只取纯文本（`ChecklistText::text`），
/// 实体（Bold / 链接 / 自定义 emoji）留给气泡卡片画。
fn checklist_preview_text(content: &Value) -> String {
    let title = crate::store::message::ChecklistView::from_content(content)
        .map(|list| list.title.text.trim().to_owned())
        .unwrap_or_default();
    if title.is_empty() {
        crate::i18n::tr_owned("own.legacy.checklist").to_owned()
    } else {
        format!("{} {title}", crate::i18n::tr_owned("own.legacy.checklist"))
    }
}

/// 富文本消息（`messageRichMessage`）的纯文本摘要。
///
/// 结构是 `content.message.blocks[]`
/// 的顺序拍平段落、列表、表格、媒体占位符与 caption。整条消息一个可读片段
/// 都没有时返回「[富文本]」，气泡正文由通用兜底部件渲染。
fn rich_message_text(content: &Value) -> String {
    let rich =
        crate::store::rich::RichMessage::from_json(content.get("message").unwrap_or(&Value::Null));
    normalize_rich_text(vec![rich.plain_text()])
}

/// 回复引用里的富文本摘要：只取第一个顶层块。
///
/// 引用块只有一行，引用预览只取「第一条内容」（例如富文本首块是图片 collage
/// 时只显示 `🖼 说明 🖼 说明`），不能把后续表格 / 列表 /
/// 小标题一起拼进来。
pub fn rich_message_preview_text(content: &Value) -> String {
    let rich =
        crate::store::rich::RichMessage::from_json(content.get("message").unwrap_or(&Value::Null));
    // 只要第一行：首块是拼贴 / 幻灯片时就是它的 caption。
    let text = rich.plain_text();
    let first = text.lines().find(|line| !line.trim().is_empty());
    match first {
        Some(line) => normalize_rich_text(vec![line.to_owned()]),
        None => normalize_rich_text(Vec::new()),
    }
}

fn normalize_rich_text(pieces: Vec<String>) -> String {
    const MAX_CHARS: usize = 120;
    let mut text = pieces
        .into_iter()
        .flat_map(|piece| {
            piece
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>()
        .join(" ");
    if text.chars().count() > MAX_CHARS {
        text = text.chars().take(MAX_CHARS).collect();
    }
    if text.is_empty() {
        crate::i18n::tr_owned("own.legacy.rich_text").to_owned()
    } else {
        text
    }
}

/// 从 TDLib `message` 对象抽出气泡视图（实现在 store::message，这里转发）。
///
/// `chat_title` 是消息所在会话的标题：频道贴文（is_channel_post）的发送者名用它兜底。
pub fn message_from_json_with_chat_title(
    message: &Value,
    users: &HashMap<i64, UserInfo>,
    chat_title: Option<&str>,
) -> MessageView {
    super::message::message_from_json_with_chat_title(message, users, chat_title)
}

/// egui 兼容入口：没有会话标题时使用默认发送者解析。
pub fn message_from_json(message: &Value, users: &HashMap<i64, UserInfo>) -> MessageView {
    super::message::message_from_json(message, users)
}

impl AvatarPhoto {
    /// 两个快照是否是同一张头像照片（TDLib 的 photo id 最可靠）。
    ///
    /// 同一个视频会出现在 `profilePhoto` / `chatPhotoInfo` / `chatPhoto` 等不同形态里，
    /// 静态档位文件 id 也各不相同；只有 `id` 在 `profilePhoto` 与 `chatPhoto` 之间保持
    /// 同一个照片身份。缺 id 的旧形态才退回静态 `file_id`。
    pub fn same_photo(&self, other: &Self) -> bool {
        if self.id != 0 && other.id != 0 {
            return self.id == other.id;
        }
        self.file_id != 0 && self.file_id == other.file_id
    }

    /// 同一张照片的后到快照只有静态文件时，继承先前从 full info 拿到的视频句柄。
    ///
    /// 只有新快照自己仍标着 `has_animation` 才继承：换了头像（photo id 不同）或
    /// 对方已经移除动态头像（`has_animation = false`）都必须丢掉旧视频，否则新静图
    /// 底下会叠着旧动画。
    pub fn adopt_animation_from(&mut self, previous: &Self) {
        if self.animation.is_none() && self.has_animation && self.same_photo(previous) {
            if previous.animation.is_some() {
                self.animation = previous.animation.clone();
                self.has_animation = true;
            }
        }
    }

    /// 从 TDLib `photo` JSON 对象解析（入站使用 JSON 实现）。
    pub fn from_json(photo: &Value, min_width: i32) -> Option<Self> {
        Self::from_json_legacy(photo, min_width)
    }

    /// 从单个 `file` JSON 对象解析（入站使用 JSON 实现）。
    pub fn from_file(file: &Value, mini_b64: Option<&str>) -> Option<Self> {
        Self::from_file_legacy(file, mini_b64)
    }

    /// photo / profilePhoto / chatPhotoInfo 三种形态（入站使用 JSON 实现）。
    pub fn from_profile_photo(value: &Value, min_width: i32) -> Option<Self> {
        Self::from_profile_photo_legacy(value, min_width)
    }
}

/// file 是否下载完成（入站使用 JSON 实现）。
pub fn file_downloaded(file: &Value) -> bool {
    file_downloaded_legacy(file)
}

/// 只返回已下载完成的本地路径（入站使用 JSON 实现）。
pub(crate) fn local_path_from_file(file: &Value) -> Option<PathBuf> {
    local_path_from_file_legacy(file)
}

impl VerificationStatus {
    /// 解析 `verification_status` JSON 对象（入站使用 JSON 实现）。
    pub fn from_json(value: Option<&Value>) -> Option<Self> {
        Self::from_json_legacy(value)
    }

    /// chat 对象的兼容解析（入站使用 JSON 实现）。
    ///
    /// 优先 `verification_status`，兼容 chat 上的 `is_verified` / `is_scam`，
    /// 以及 `type` 里的 Scam / Fake 标记。
    pub fn from_chat_json(chat: &Value) -> Self {
        Self::from_chat_json_legacy(chat)
    }
}

/// emoji status 的自定义 emoji id（入站使用 JSON 实现）。
fn emoji_status_custom_id(status: Option<&Value>) -> Option<i64> {
    emoji_status_custom_id_legacy(status)
}

/// emoji 状态对象 emojiStatus → 自定义 emoji id（会话列表 / updateChatEmojiStatus 共用）。
///
/// 普通自定义状态取 custom_emoji_id，升级礼物取 model_custom_emoji_id。
pub fn emoji_status_custom_emoji_id(status: &Value) -> Option<i64> {
    emoji_status_custom_id(Some(status))
}

impl UserInfo {
    /// 从 TDLib user JSON 解析（入站使用 JSON 实现）。
    pub fn from_json(user: &Value) -> Option<Self> {
        Self::from_json_legacy(user)
    }

    /// 应用 TDLib `updateUserStatus.status`：只刷新在线状态，其它资料字段保持不变。
    ///
    /// TDLib 的在线 / 离线变化只走 `updateUserStatus`（`updateUser` 只在资料字段变化时
    /// 下发），所以这里必须单独处理，否则会话列表的在线点和资料页状态永远停在首帧。
    pub fn apply_status(&mut self, status: &Value) {
        let (online, last_seen, presence) = user_status_from_json_legacy(Some(status));
        let is_regular = self.is_regular_user();
        self.online = online && is_regular;
        self.last_seen = last_seen;
        // 非普通用户账号的在线 presence 一并清空，状态行不会出现「在线」。
        self.presence = if is_regular {
            presence
        } else {
            Presence::Empty
        };
    }
}

/// 解析 `chatFolderInfo` JSON（入站使用 JSON 实现）。
pub fn td_folder_from_json(value: &Value) -> Option<TdFolder> {
    td_folder_from_json_legacy(value)
}

/// 从 TDLib chat JSON 解析列表项（入站使用 JSON 实现）。
pub fn chat_from_json(chat: &Value) -> Option<ChatItem> {
    chat_from_json_legacy(chat)
}

/// supergroup 是否至少有一个公开用户名（入站使用 JSON 实现）。
pub(crate) fn supergroup_has_active_username(supergroup: &Value) -> bool {
    supergroup_has_active_username_legacy(supergroup)
}

/// chat.positions.source → 菜单过滤用的来源标记（入站使用 JSON 实现）。
pub(crate) fn chat_source_flags(chat: &Value) -> (bool, bool, bool) {
    chat_source_flags_legacy(chat)
}

/// 正文摘要（入站使用 JSON 实现）。
pub fn content_text(content: &Value) -> String {
    content_text_legacy(content)
}

/// 最后一条消息的媒体类型（入站使用 JSON 实现）。
pub(crate) fn media_kind(content: &Value) -> Option<MediaKind> {
    media_kind_legacy(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn chat_photo_prefers_small_animation() {
        let small_file = json!({
            "id": 22,
            "local": {"is_downloading_completed": true, "path": "small.mp4"}
        });
        let big_file = json!({
            "id": 23,
            "local": {"is_downloading_completed": true, "path": "big.mp4"}
        });
        let value = json!({
            "@type": "chatPhoto",
            "id": "6161243612931364106",
            "sizes": [{
                "width": 160,
                "height": 160,
                "photo": {"id": 11, "local": {"is_downloading_completed": true, "path": "s.jpg"}}
            }],
            "small_animation": {"file": small_file},
            "animation": {"file": big_file}
        });
        let photo = AvatarPhoto::from_profile_photo(&value, 160).expect("chatPhoto");
        assert_eq!(photo.id, 6_161_243_612_931_364_106);
        assert!(photo.has_animation);
        let animation = photo.animation.expect("animation");
        assert_eq!(animation.file_id, 22);
        assert_eq!(
            animation.local_path.as_deref(),
            Some(std::path::Path::new("small.mp4"))
        );
    }

    #[test]
    fn chat_photo_falls_back_to_big_animation() {
        let value = json!({
            "@type": "chatPhoto",
            "id": "7",
            "sizes": [{
                "width": 160,
                "height": 160,
                "photo": {"id": 11, "local": {"is_downloading_completed": true, "path": "s.jpg"}}
            }],
            "small_animation": {"file": {"id": 0}},
            "animation": {"file": {"id": 23}}
        });
        let photo = AvatarPhoto::from_profile_photo(&value, 160).expect("chatPhoto");
        assert_eq!(photo.animation.expect("animation").file_id, 23);
    }

    #[test]
    fn profile_photo_marks_animation_pending() {
        let value = json!({
            "@type": "profilePhoto",
            "id": 99,
            "small": {"id": 1},
            "big": {"id": 2},
            "has_animation": true
        });
        let photo = AvatarPhoto::from_profile_photo(&value, 160).expect("profilePhoto");
        assert!(photo.has_animation);
        assert!(photo.animation.is_none());
        assert_eq!(photo.file_id, 1);
    }

    #[test]
    fn avatar_photo_reads_remote_unique_id() {
        let value = json!({
            "@type": "profilePhoto",
            "id": 99,
            "small": {"id": 1, "remote": {"unique_id": "unique-small"}},
            "big": {"id": 2, "remote": {"unique_id": "unique-big"}},
            "has_animation": false
        });
        let photo = AvatarPhoto::from_profile_photo(&value, 160).expect("profilePhoto");
        assert_eq!(photo.file_unique_id, "unique-small");

        let chat_photo = json!({
            "@type": "chatPhoto",
            "id": "7",
            "sizes": [{
                "width": 160,
                "height": 160,
                "photo": {"id": 11, "remote": {"unique_id": "unique-chat"}}
            }]
        });
        let photo = AvatarPhoto::from_profile_photo(&chat_photo, 160).expect("chatPhoto");
        assert_eq!(photo.file_unique_id, "unique-chat");

        let thumbnail = json!({"id": 12, "remote": {"unique_id": "unique-file"}});
        let photo = AvatarPhoto::from_file(&thumbnail, None).expect("file");
        assert_eq!(photo.file_unique_id, "unique-file");
    }

    #[test]
    fn animation_inherits_only_for_same_photo() {
        let animation = AvatarAnimation {
            file_id: 42,
            local_path: None,
        };
        let mut next = AvatarPhoto {
            id: 99,
            file_id: 200,
            has_animation: true,
            ..Default::default()
        };
        let previous = AvatarPhoto {
            id: 99,
            file_id: 100,
            animation: Some(animation.clone()),
            has_animation: true,
            ..Default::default()
        };
        next.adopt_animation_from(&previous);
        assert_eq!(next.animation, Some(animation.clone()));

        let mut changed = AvatarPhoto {
            id: 100,
            file_id: 300,
            ..Default::default()
        };
        changed.adopt_animation_from(&previous);
        assert!(changed.animation.is_none());

        let mut removed = AvatarPhoto {
            id: 99,
            file_id: 200,
            has_animation: false,
            ..Default::default()
        };
        removed.adopt_animation_from(&previous);
        assert!(removed.animation.is_none());
    }

    #[test]
    fn same_photo_falls_back_to_static_file_without_ids() {
        let left = AvatarPhoto {
            file_id: 7,
            ..Default::default()
        };
        let right = AvatarPhoto {
            file_id: 7,
            ..Default::default()
        };
        assert!(left.same_photo(&right));
        assert!(!left.same_photo(&AvatarPhoto {
            file_id: 8,
            ..Default::default()
        }));
    }
}

#[cfg(test)]
mod unread_prompt_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn chat_parses_unread_mention_and_reaction_counts() {
        let chat = json!({
            "id": 101,
            "title": "Team",
            "type": {"@type": "chatTypeBasicGroup", "basic_group_id": 7},
            "unread_count": 2,
            "unread_mention_count": "3",
            "unread_reaction_count": 4,
            "positions": []
        });
        let item = chat_from_json(&chat).expect("chat should parse");
        assert_eq!(item.unread_mention_count, 3);
        assert_eq!(item.unread_reaction_count, 4);
    }
}

#[cfg(test)]
mod subtitle_tests {
    use super::*;
    use serde_json::json;

    fn user(value: Value) -> UserInfo {
        UserInfo::from_json(&value).expect("user should parse")
    }

    #[test]
    fn status_text_follows_unigram_last_seen_order() {
        for id in [777000, 333000, 42777] {
            let service = user(json!({
                "id": id,
                "first_name": "Telegram",
                "status": {"@type": "userStatusOffline", "was_online": 100},
                "type": {"@type": "userTypeRegular"}
            }));
            assert_eq!(
                service.status_text(1_000),
                crate::i18n::tr("ServiceNotifications", "Service notifications"),
                "id={id}"
            );
        }
        let online_service = user(json!({
            "id": 777000,
            "first_name": "Telegram",
            "status": {"@type": "userStatusOnline"},
            "type": {"@type": "userTypeRegular"}
        }));
        assert!(!online_service.online);
        assert!(!online_service.shows_online_dot());
        assert_eq!(
            online_service.status_text(1_000),
            crate::i18n::tr("ServiceNotifications", "Service notifications")
        );
        // TDLib option 配置的其它 id 同样是服务通知（不能只硬编码 777000）。
        assert!(is_service_notifications_id(42777, None));
        assert!(is_service_notifications_id(999_001, Some(999_001)));
        assert!(!is_service_notifications_id(0, Some(0)));
        assert!(!is_service_notifications_id(42, None));

        let support = user(json!({
            "id": 42,
            "first_name": "Support",
            "is_support": true,
            "status": {"@type": "userStatusOnline"},
            "type": {"@type": "userTypeRegular"}
        }));
        assert_eq!(
            support.status_text(1_000),
            crate::i18n::tr("SupportStatus", "support")
        );
        let support_id = user(json!({
            "id": 4244000,
            "first_name": "Telegram Support",
            "status": {"@type": "userStatusOnline"},
            "type": {"@type": "userTypeRegular"}
        }));
        assert_eq!(
            support_id.status_text(1_000),
            crate::i18n::tr("SupportStatus", "support")
        );
        assert!(!support_id.shows_online_dot());

        let dau = user(json!({
            "id": 43,
            "first_name": "Agent",
            "usernames": {"active_usernames": ["helper_agent"]},
            "status": {"@type": "userStatusOffline", "was_online": 100},
            "type": {"@type": "userTypeBot", "active_user_count": 320}
        }));
        assert_eq!(dau.bot_active_user_count, 320);
        assert_eq!(
            dau.status_text(1_000),
            crate::i18n::tr_plural_grouped("BotDAU", "{n} 位月活用户", 320)
        );
    }

    #[test]
    fn status_text_bot_suffix_uses_first_active_username() {
        let cases = [
            ("helper_agent", "BotTypeAgent", "Agent"),
            ("helper_ai", "BotTypeAI", "AI"),
            ("helper_app", "BotTypeApp", "App"),
            ("helper_game", "BotTypeGame", "Game"),
            ("helper_gay", "BotTypeNonBinary", "Non-binary"),
            ("helper_bot", "Bot", "bot"),
        ];
        for (username, key, fallback) in cases {
            let bot = user(json!({
                "id": 44,
                "first_name": "Bot",
                "usernames": {
                    "active_usernames": [username],
                    "editable_username": "editable_bot"
                },
                "type": {
                    "@type": "userTypeBot",
                    "active_user_count": 0,
                    "can_read_all_group_messages": true
                }
            }));
            assert_eq!(bot.active_username.as_deref(), Some(username));
            assert!(bot.is_bot);
            assert!(bot.bot_can_read_all_group_messages);
            assert_eq!(
                bot.status_text(1_000),
                crate::i18n::tr(key, fallback),
                "username={username}"
            );
        }

        let upper = user(json!({
            "id": 45,
            "first_name": "Bot",
            "usernames": {"active_usernames": ["HelperAgent"]},
            "type": {"@type": "userTypeBot", "active_user_count": 0}
        }));
        assert_eq!(
            upper.status_text(1_000),
            crate::i18n::tr("BotTypeAgent", "Agent")
        );

        // Unigram 的 HasActiveUsername 只看 active_usernames；editable_username 不能决定类型。
        let inactive = user(json!({
            "id": 46,
            "first_name": "Bot",
            "usernames": {
                "active_usernames": [],
                "editable_username": "helper_ai"
            },
            "type": {"@type": "userTypeBot", "active_user_count": 0}
        }));
        assert_eq!(inactive.status_text(1_000), crate::i18n::tr("Bot", "bot"));
    }

    #[test]
    fn unknown_placeholder_needs_fetch_and_never_claims_long_offline() {
        let unknown = user(json!({
            "id": 47,
            "first_name": "",
            "status": {"@type": "userStatusEmpty"},
            "type": {"@type": "userTypeUnknown"}
        }));
        assert!(unknown.deleted);
        assert!(unknown.needs_fetch);
        assert_eq!(unknown.status_text(1_000), "");
        assert!(!is_support_account(47, false));
        assert!(is_support_account(4244000, false));
    }

    #[test]
    fn inaccessible_placeholder_is_marked_and_not_deleted() {
        let hidden = user(json!({
            "id": 48,
            "first_name": "",
            "status": {"@type": "userStatusEmpty"},
            "have_access": false,
            "type": {"@type": "userTypeRegular"}
        }));
        assert!(hidden.inaccessible);
        assert!(!hidden.needs_fetch);
        assert!(!hidden.deleted);
    }

    #[test]
    fn official_hidden_bot_ids_match_tdlib_defaults_and_options() {
        for id in [1271266957, 708513] {
            assert!(is_replies_bot_id(id, None), "replies id={id}");
            assert!(!is_verification_codes_bot_id(id, None));
        }
        assert!(is_replies_bot_id(12345, Some(12345)));
        assert!(!is_replies_bot_id(0, Some(0)));
        assert!(is_verification_codes_bot_id(489000, None));
        assert!(is_verification_codes_bot_id(12345, Some(12345)));
        assert!(!is_verification_codes_bot_id(1271266957, None));
        assert!(!is_verification_codes_bot_id(0, Some(0)));
    }

    #[test]
    fn header_subtitle_matches_unigram_group_channel_and_online_rules() {
        let members = crate::i18n::tr_plural_grouped("Members", "{n} 位成员", 1785);
        let online = crate::i18n::tr_plural_grouped("OnlineCount", "{n} 人在线", 24);
        let group = chat_header_subtitle(ChatHeaderSubtitleInput {
            kind: ChatKind::Group,
            member_count: Some(1785),
            online_member_count: 24,
            ..Default::default()
        });
        assert_eq!(group, format!("{members}, {online}"));

        for count in [0, 1] {
            let subtitle = chat_header_subtitle(ChatHeaderSubtitleInput {
                kind: ChatKind::Group,
                member_count: Some(1785),
                online_member_count: count,
                ..Default::default()
            });
            assert_eq!(subtitle, members);
        }

        let subscribers = crate::i18n::tr_plural_grouped("Subscribers", "{n} 位订阅者", 641_553);
        let channel = chat_header_subtitle(ChatHeaderSubtitleInput {
            kind: ChatKind::Channel,
            member_count: Some(641_553),
            online_member_count: 4,
            ..Default::default()
        });
        // 频道只显示订阅者数；在线人数只拼在群组上（对齐 Telegram-Android getChatSubtitle）。
        assert_eq!(channel, subscribers);

        // 未拿到计数时留空，不再用「Groups / Channels」类型名冒充状态。
        assert_eq!(
            chat_header_subtitle(ChatHeaderSubtitleInput {
                kind: ChatKind::Group,
                member_count: Some(0),
                ..Default::default()
            }),
            ""
        );
        assert_eq!(
            chat_header_subtitle(ChatHeaderSubtitleInput {
                kind: ChatKind::Channel,
                member_count: None,
                ..Default::default()
            }),
            ""
        );
    }

    #[test]
    fn header_subtitle_empty_for_saved_replies_and_verification_bots() {
        assert_eq!(
            chat_header_subtitle(ChatHeaderSubtitleInput {
                kind: ChatKind::Saved,
                user_status: Some("online"),
                ..Default::default()
            }),
            ""
        );
        for (replies, verification) in [(true, false), (false, true)] {
            // 包括 user 未缓存、ChatKind 还没纠正成 Bot 的 Private 情况。
            for kind in [ChatKind::Bot, ChatKind::Private] {
                assert_eq!(
                    chat_header_subtitle(ChatHeaderSubtitleInput {
                        kind,
                        user_status: Some("bot"),
                        is_service_notifications: false,
                        is_replies_bot: replies,
                        is_verification_codes_bot: verification,
                        ..Default::default()
                    }),
                    "",
                    "kind={kind:?} replies={replies} verification={verification}"
                );
            }
        }
        assert_eq!(
            chat_header_subtitle(ChatHeaderSubtitleInput {
                kind: ChatKind::Bot,
                user_status: Some("Agent"),
                ..Default::default()
            }),
            "Agent"
        );
        // self.users 尚未缓存该 user 时：服务通知账号仍必须显示 ServiceNotifications。
        for kind in [ChatKind::Private, ChatKind::Bot] {
            assert_eq!(
                chat_header_subtitle(ChatHeaderSubtitleInput {
                    kind,
                    user_status: None,
                    is_service_notifications: true,
                    ..Default::default()
                }),
                crate::i18n::tr("ServiceNotifications", "Service notifications"),
                "kind={kind:?}"
            );
        }
    }

    #[test]
    fn header_subtitle_matches_unigram_basic_group_and_secret_rules() {
        assert_eq!(
            chat_header_subtitle(ChatHeaderSubtitleInput {
                kind: ChatKind::Group,
                member_count: Some(12),
                basic_group_left: true,
                ..Default::default()
            }),
            crate::i18n::tr("YouLeft", "YouLeft")
        );
        assert_eq!(
            chat_header_subtitle(ChatHeaderSubtitleInput {
                kind: ChatKind::Secret,
                user_status: Some("online"),
                ..Default::default()
            }),
            "online"
        );
        assert_eq!(
            chat_header_subtitle(ChatHeaderSubtitleInput {
                kind: ChatKind::Private,
                user_status: None,
                ..Default::default()
            }),
            ""
        );
        assert_eq!(
            chat_header_subtitle(ChatHeaderSubtitleInput {
                kind: ChatKind::Group,
                direct_messages_group: true,
                member_count: Some(12),
                ..Default::default()
            }),
            crate::i18n::tr("ChatMessageSuggestions", "MonoforumMessages")
        );
    }
}
