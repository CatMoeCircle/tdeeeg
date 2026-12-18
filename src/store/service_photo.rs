//! 聊天头像变更服务消息（`messageChatChangePhoto` / `messageSuggestProfilePhoto`）。
//!
//! TDLib 在这些 content 的 `photo` 字段里内嵌完整的 `chatPhoto`：卡片预览与查看器
//! 都直接吃这份快照，不再额外请求 `getChat` / `getChatPhotos`。

use std::path::PathBuf;

use serde_json::Value;

use super::models::{int_at, local_path_from_file, AvatarPhoto};

/// 卡片圆形预览需要的档位（96pt 在 2x 下约 192px）。
const PREVIEW_SIDE: i32 = 240;
/// 查看器优先取的大图档位；没有更大档时回退到预览档。
const VIEWER_SIDE: i32 = 1600;

/// 服务消息里的头像快照。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServicePhotoView {
    /// 卡片圆形预览（最小够用档）。
    pub preview: AvatarPhoto,
    /// 查看器用的更大档；与预览相同时为 `None`。
    pub full: Option<AvatarPhoto>,
    /// 动态头像（`chatPhoto.animation`）。
    pub animation: Option<ServicePhotoAnimation>,
}

impl ServicePhotoView {
    /// 从 `messageChatChangePhoto` / `messageSuggestProfilePhoto` 的 content 解析。
    pub fn from_message_content(data: &Value) -> Option<Self> {
        let photo = data.get("photo").filter(|value| !value.is_null())?;
        let preview = AvatarPhoto::from_json(photo, PREVIEW_SIDE)?;
        let full =
            AvatarPhoto::from_json(photo, VIEWER_SIDE).filter(|candidate| candidate != &preview);
        Some(Self {
            preview,
            full,
            animation: animation_of(photo),
        })
    }

    /// 图片查看器的候选尺寸：先大图，再预览。
    pub fn viewer_candidates(&self) -> Vec<AvatarPhoto> {
        let mut candidates = Vec::with_capacity(2);
        if let Some(full) = self.full.clone() {
            candidates.push(full);
        }
        candidates.push(self.preview.clone());
        candidates
    }

    /// 动态头像的视频按钮与普通头像的图片按钮使用的 key。
    pub fn action_key(&self) -> &'static str {
        if self.animation.is_some() {
            "ViewVideoAction"
        } else {
            "ViewPhotoAction"
        }
    }
}

/// 动态头像的可播放文件句柄。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServicePhotoAnimation {
    pub file_id: i32,
    pub size: u64,
    pub local_path: Option<PathBuf>,
}

fn animation_of(photo: &Value) -> Option<ServicePhotoAnimation> {
    let file = photo
        .pointer("/animation/file")
        .filter(|value| !value.is_null())?;
    let file_id = int_at(file, "/id")
        .and_then(|value| i32::try_from(value).ok())
        .filter(|value| *value > 0)?;
    let size = int_at(file, "/size").unwrap_or(0).max(0) as u64;
    Some(ServicePhotoAnimation {
        file_id,
        size,
        local_path: local_path_from_file(file),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn photo_content(animation: Option<Value>) -> Value {
        json!({
            "@type": "messageChatChangePhoto",
            "photo": {
                "@type": "chatPhoto",
                "id": "9001",
                "sizes": [
                    {
                        "@type": "photoSize",
                        "type": "s",
                        "width": 320,
                        "height": 320,
                        "photo": {
                            "@type": "file",
                            "id": 9002,
                            "size": 4096,
                            "expected_size": 4096,
                            "local": {
                                "path": "assets/app/icon-512.png",
                                "is_downloading_completed": true
                            }
                        }
                    }
                ],
                "animation": animation,
            }
        })
    }

    #[test]
    fn parses_preview_and_viewer_candidates() {
        let view = ServicePhotoView::from_message_content(&photo_content(None)).expect("头像");
        assert_eq!(view.preview.file_id, 9002);
        assert_eq!(
            view.preview.local_path.as_deref(),
            Some(std::path::Path::new("assets/app/icon-512.png"))
        );
        assert_eq!(view.viewer_candidates().len(), 1);
        assert_eq!(view.action_key(), "ViewPhotoAction");
    }

    #[test]
    fn animated_photo_uses_unigram_video_key() {
        let view = ServicePhotoView::from_message_content(&photo_content(Some(json!({
            "@type": "animatedChatPhoto",
            "length": 3,
            "file": { "@type": "file", "id": 9003, "size": 8192 },
            "main_frame_timestamp": 0.0
        }))))
        .expect("动态头像");
        let animation = view.animation.as_ref().expect("动画文件");
        assert_eq!(animation.file_id, 9003);
        assert_eq!(animation.size, 8192);
        assert_eq!(view.action_key(), "ViewVideoAction");
    }
}
