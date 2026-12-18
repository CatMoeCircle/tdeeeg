//! 投票媒体（TDLib `InputPollMedia` 的框架无关模型）。
//!
//! - **选项**可带：图片 / 视频 / 贴纸 / 位置 / 链接；
//! - **简介**可带：图片 / 视频 / 音乐 / 位置。
//!
//! 这里只保存模型，TDLib 构造在 `app::chat_actions_ext` 里做（§5.1 分层）。

use std::path::PathBuf;

/// 一条投票媒体的种类。菜单显示顺序保持一致。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollMediaKind {
    Photo,
    Video,
    Audio,
    Sticker,
    Location,
    Link,
}

/// 投票媒体。
#[derive(Clone, Debug, PartialEq)]
pub enum PollMedia {
    Photo {
        path: PathBuf,
        width: i32,
        height: i32,
    },
    Video {
        path: PathBuf,
        width: i32,
        height: i32,
        duration: i32,
    },
    Audio {
        path: PathBuf,
        duration: i32,
    },
    /// 贴纸：TDLib 要的是 file_id（不是本地路径），只能从贴纸面板里选。
    Sticker {
        file_id: i32,
        width: i32,
        height: i32,
        /// 面板里展示用的 emoji / 名称。
        name: String,
    },
    Location {
        latitude: f64,
        longitude: f64,
        /// 地点标题（可选，聊天里显示在缩略图下方）。
        title: String,
        /// 地点地址（可选）。
        address: String,
    },
    Link {
        url: String,
    },
}

/// 介质可以挂在哪里：描述区 / 某个选项。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollMediaTarget {
    Description,
    Option(usize),
}

impl PollMedia {
    pub fn kind(&self) -> PollMediaKind {
        match self {
            PollMedia::Photo { .. } => PollMediaKind::Photo,
            PollMedia::Video { .. } => PollMediaKind::Video,
            PollMedia::Audio { .. } => PollMediaKind::Audio,
            PollMedia::Sticker { .. } => PollMediaKind::Sticker,
            PollMedia::Location { .. } => PollMediaKind::Location,
            PollMedia::Link { .. } => PollMediaKind::Link,
        }
    }

    /// 是否允许挂在选项上（选项支持图片 / 视频 / 贴纸 / 位置 / 链接）。
    pub fn allowed_for_option(&self) -> bool {
        matches!(
            self,
            PollMedia::Photo { .. }
                | PollMedia::Video { .. }
                | PollMedia::Sticker { .. }
                | PollMedia::Location { .. }
                | PollMedia::Link { .. }
        )
    }

    /// 是否允许挂在描述上（描述支持图片 / 视频 / 音乐 / 位置）。
    pub fn allowed_for_description(&self) -> bool {
        matches!(
            self,
            PollMedia::Photo { .. }
                | PollMedia::Video { .. }
                | PollMedia::Audio { .. }
                | PollMedia::Location { .. }
        )
    }

    /// 预览里显示的一行文字（文件名 / 链接 / 坐标）。
    pub fn label(&self) -> String {
        match self {
            PollMedia::Photo { path, .. }
            | PollMedia::Video { path, .. }
            | PollMedia::Audio { path, .. } => path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_string(),
            PollMedia::Sticker { name, .. } => name.clone(),
            PollMedia::Location {
                latitude,
                longitude,
                ..
            } => format!("{latitude:.5}, {longitude:.5}"),
            PollMedia::Link { url } => url.clone(),
        }
    }

    /// 预览左侧的图标（线性图标，见 components/icons.rs）。
    pub fn icon(&self) -> crate::data::icons::Icon {
        use crate::data::icons::Icon;
        match self.kind() {
            PollMediaKind::Photo => Icon::Image,
            PollMediaKind::Video => Icon::Video,
            PollMediaKind::Audio => Icon::Music,
            // 仓库没有专门的贴纸线性图标，用笑脸（贴纸面板的入口图标）代替。
            PollMediaKind::Sticker => Icon::Smile,
            PollMediaKind::Location => Icon::MapPin,
            PollMediaKind::Link => Icon::Link2,
        }
    }
}

/// 媒体菜单里的一项（顺序固定）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollMediaMenuAction {
    /// 从本地选图片 / 视频（选项与描述都有）。
    Gallery,
    /// 从本地选音乐（只有描述有）。
    Audio,
    /// 打开贴纸面板（只有选项有）。
    Sticker,
    /// 选位置。
    Location,
    /// 输入链接（只有选项有）。
    Link,
    /// 移除当前媒体。
    Remove,
}

impl PollMediaMenuAction {
    /// 该目标下这一项是否出现。
    pub fn visible(self, target: PollMediaTarget) -> bool {
        match (self, target) {
            (PollMediaMenuAction::Audio, PollMediaTarget::Description) => true,
            (PollMediaMenuAction::Audio, PollMediaTarget::Option(_)) => false,
            (PollMediaMenuAction::Sticker, PollMediaTarget::Option(_)) => true,
            (PollMediaMenuAction::Sticker, PollMediaTarget::Description) => false,
            (PollMediaMenuAction::Link, PollMediaTarget::Option(_)) => true,
            (PollMediaMenuAction::Link, PollMediaTarget::Description) => false,
            (PollMediaMenuAction::Remove, _) => true,
            _ => true,
        }
    }

    pub fn label(self) -> String {
        use crate::i18n;
        match self {
            PollMediaMenuAction::Gallery => i18n::web("chat.photosAndVideos", "图片和视频"),
            PollMediaMenuAction::Audio => i18n::tr("AttachMusic", "音乐"),
            PollMediaMenuAction::Sticker => i18n::tr("AttachSticker", "贴纸"),
            PollMediaMenuAction::Location => i18n::tr("AttachLocation", "位置"),
            PollMediaMenuAction::Link => i18n::tr_own("链接"),
            PollMediaMenuAction::Remove => i18n::tr_own("移除"),
        }
    }

    pub fn icon(self) -> crate::data::icons::Icon {
        use crate::data::icons::Icon;
        match self {
            PollMediaMenuAction::Gallery => Icon::Image,
            PollMediaMenuAction::Audio => Icon::Music,
            PollMediaMenuAction::Sticker => Icon::Smile,
            PollMediaMenuAction::Location => Icon::MapPin,
            PollMediaMenuAction::Link => Icon::Link2,
            PollMediaMenuAction::Remove => Icon::Trash2,
        }
    }
}

/// 检查「这种媒体能不能挂在这个目标上」，不合法返回给用户看的原因。
///
/// 由 App 侧在选完文件后调用：UI 层的菜单已经过滤过一次，这里是第二层防御
///（V1），直达 / 拖动 / 以后新增的入口都绕不过去。
pub fn check_target(target: PollMediaTarget, media: &PollMedia) -> Result<(), String> {
    match target {
        PollMediaTarget::Description => {
            if media.allowed_for_description() {
                Ok(())
            } else {
                Err(crate::i18n::tr_text("简介不支持这种媒体"))
            }
        }
        PollMediaTarget::Option(_) => {
            if media.allowed_for_option() {
                Ok(())
            } else {
                Err(crate::i18n::tr_text("投票选项不支持这种媒体"))
            }
        }
    }
}

/// 某个目标下按顺序出现的菜单项。
///
/// [PollMediaMenuAction::Sticker] 暂不列出：贴纸要 TDLib file_id，而本客户端的贴纸面板
/// 还没把选中项暴露给 P0 弹窗。按 V2「接不上 TDLib 的菜单项不显示」，这里直接不出现，
/// 不画一个点了没反应的假入口。
pub fn menu_actions(target: PollMediaTarget) -> Vec<PollMediaMenuAction> {
    use PollMediaMenuAction::*;
    [Gallery, Audio, Location, Link, Remove]
        .into_iter()
        .filter(|action| action.visible(target))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn option_menu_has_gallery_link_and_location_but_no_audio() {
        let actions = menu_actions(PollMediaTarget::Option(0));
        assert!(actions.contains(&PollMediaMenuAction::Gallery));
        assert!(actions.contains(&PollMediaMenuAction::Link));
        assert!(actions.contains(&PollMediaMenuAction::Location));
        assert!(!actions.contains(&PollMediaMenuAction::Audio));
        // 贴纸暂不支持：不显示假入口（V2）。
        assert!(!actions.contains(&PollMediaMenuAction::Sticker));
    }

    #[test]
    fn description_menu_has_audio_but_no_sticker_or_link() {
        let actions = menu_actions(PollMediaTarget::Description);
        assert!(actions.contains(&PollMediaMenuAction::Audio));
        assert!(!actions.contains(&PollMediaMenuAction::Sticker));
        assert!(!actions.contains(&PollMediaMenuAction::Link));
    }

    #[test]
    fn media_visibility_follows_web_rules() {
        let audio = PollMedia::Audio {
            path: PathBuf::from("a.mp3"),
            duration: 0,
        };
        assert!(audio.allowed_for_description());
        assert!(!audio.allowed_for_option());
        let link = PollMedia::Link {
            url: "https://t.me".into(),
        };
        assert!(link.allowed_for_option());
        assert!(!link.allowed_for_description());
    }
}
