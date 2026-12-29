//! 贴纸包详情：打开 / 安装切换 / 分享 / 复制链接。
//!
//! 链接一律走 TDLib `getInternalLink(internalLinkTypeStickerSet, is_http = true)`，
//! 不在本地拼 `t.me/addstickers/...`；分享到会话时发送 TDLib 返回的链接。

use super::*;
use crate::tdlib::api::td_api as td;
use crate::ui::overlays::sticker_set::{StickerSetAction, StickerSetData};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LinkPurpose {
    Copy,
    Share,
}

impl LinkPurpose {
    fn as_str(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Share => "share",
        }
    }
}

impl App {
    /// 点击消息贴纸：打开所属贴纸包详情。
    pub(crate) fn open_sticker_set(&mut self, set_id: i64) {
        if set_id <= 0 {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.this_sticker_is_not_part_of_a_sticker_set",
            ));
            return;
        }
        if self.mock {
            #[cfg(feature = "demo")]
            {
                self.sticker_set.open_demo(set_id);
                return;
            }
            #[cfg(not(feature = "demo"))]
            {
                crate::ui::components::toast::info(crate::i18n::tr_owned(
                    "own.appdata.demo_data_works_offline",
                ));
                return;
            }
        }
        let key = self.sticker_set.begin_load(set_id);
        if !self
            .queue
            .push(key, Priority::High, td::get_sticker_set(set_id))
        {
            let message =
                crate::i18n::tr_owned("own.appdata.the_request_queue_is_full_try_again_later");
            self.sticker_set.set_error(message.clone());
            crate::ui::components::toast::error(message);
        }
    }

    /// 贴纸包详情浮层的动作分发。
    pub(crate) fn handle_sticker_set_action(&mut self, action: StickerSetAction) {
        match action {
            StickerSetAction::Close => self.sticker_set.close(),
            StickerSetAction::ToggleInstalled { set_id, install } => {
                self.change_sticker_set_installed(set_id, install)
            }
            StickerSetAction::Share { set_id } => {
                self.request_sticker_set_link(set_id, LinkPurpose::Share)
            }
            StickerSetAction::CopyLink { set_id } => {
                self.request_sticker_set_link(set_id, LinkPurpose::Copy)
            }
        }
    }

    fn change_sticker_set_installed(&mut self, set_id: i64, install: bool) {
        if self.mock {
            #[cfg(feature = "demo")]
            {
                self.sticker_set.toggle_demo_installed();
                crate::ui::components::toast::success(crate::i18n::tr(
                    if install {
                        "AddStickersInstalled"
                    } else {
                        "StickersRemoved"
                    },
                    if install {
                        "已添加贴纸"
                    } else {
                        "已移除贴纸"
                    },
                ));
                return;
            }
            #[cfg(not(feature = "demo"))]
            {
                crate::ui::components::toast::info(crate::i18n::tr_owned(
                    "own.appdata.demo_data_works_offline",
                ));
                return;
            }
        }
        self.sticker_set.set_busy(true);
        let key = format!("sticker_dialog_change:{set_id}:{install}");
        if !self.queue.push(
            key,
            Priority::High,
            td::change_sticker_set(set_id, install, false),
        ) {
            self.sticker_set.set_busy(false);
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.the_request_queue_is_full_try_again_later",
            ));
        }
    }

    fn request_sticker_set_link(&mut self, set_id: i64, purpose: LinkPurpose) {
        let Some((name, expect_custom_emoji)) = self.sticker_set.data().and_then(|data| {
            (data.id == set_id && !data.name.trim().is_empty())
                .then(|| (data.name.trim().to_owned(), data.is_custom_emoji))
        }) else {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.no_link_is_available_for_this_sticker_pack",
            ));
            return;
        };
        if self.mock {
            crate::ui::components::toast::info(crate::i18n::tr_owned(
                "own.appdata.demo_data_works_offline",
            ));
            return;
        }
        let Some(key) = self.sticker_set.begin_link(purpose.as_str()) else {
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.no_link_is_available_for_this_sticker_pack",
            ));
            return;
        };
        let request = td::get_internal_link(
            td::InternalLinkType::internalLinkTypeStickerSet {
                sticker_set_name: name,
                expect_custom_emoji,
            },
            true,
        );
        if !self.queue.push(key, Priority::High, request) {
            self.sticker_set.finish_link();
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.the_request_queue_is_full_try_again_later",
            ));
        }
    }

    /// 复用转发选择器后的发送：把同一条链接发给选中的会话。
    pub(crate) fn share_sticker_link(
        &mut self,
        chat_ids: &[i64],
        topics: &[(i64, crate::store::topics::TopicId)],
        link: &str,
        comment: &str,
    ) {
        if self.mock {
            crate::ui::components::toast::info(crate::i18n::tr_owned(
                "own.appdata.demo_data_works_offline",
            ));
            return;
        }
        let chat_ids = self.allowed_forward_targets(chat_ids);
        if chat_ids.is_empty() {
            return;
        }
        let text = if comment.trim().is_empty() {
            link.to_owned()
        } else {
            format!("{}\n{link}", comment.trim())
        };
        for chat_id in chat_ids.iter().copied().filter(|id| *id != 0) {
            let mut selected: Vec<_> = topics
                .iter()
                .filter(|(id, _)| *id == chat_id)
                .map(|(_, topic)| Some(*topic))
                .collect();
            if selected.is_empty() {
                let default_topic = self
                    .chat_by_id(chat_id)
                    .filter(|chat| chat.is_forum_group())
                    .map(|_| crate::store::topics::TopicId::Forum(1));
                selected.push(default_topic);
            }
            for topic in selected {
                let content = td::InputMessageContent::inputMessageText {
                    text: td::FormattedText::formattedText {
                        text: text.clone(),
                        entities: Vec::new(),
                    },
                    link_preview_options: None,
                    clear_draft: false,
                };
                let mut request = td::send_message(chat_id, content);
                if let Some(topic) = topic {
                    request =
                        request.topic_id(crate::app::chat_actions::forward_topic_input(topic));
                }
                let key = format!(
                    "sticker_dialog_share_link:{chat_id}:{}:{}",
                    crate::app::chat_actions::forward_topic_key(topic),
                    unix_now()
                );
                if !self.queue.push(key, Priority::High, request) {
                    crate::ui::components::toast::error(crate::i18n::tr_owned(
                        "own.appdata.the_request_queue_is_full_try_again_later",
                    ));
                }
            }
        }
    }

    /// 贴纸包相关请求回包；返回 true 表示已消费。
    pub(crate) fn handle_sticker_set_response(
        &mut self,
        kind: &str,
        extra: &str,
        update: &Value,
    ) -> bool {
        if let Some(rest) = extra.strip_prefix("sticker_dialog_set:") {
            let mut parts = rest.split(':');
            let set_id = parts.next().and_then(|value| value.parse::<i64>().ok());
            let rev = parts.next().and_then(|value| value.parse::<u64>().ok());
            let (Some(set_id), Some(rev)) = (set_id, rev) else {
                return true;
            };
            if kind != "stickerSet" {
                eprintln!("[sticker-set] getStickerSet {set_id} 回包不是 stickerSet：{kind}");
                self.sticker_set.fail_set(
                    set_id,
                    rev,
                    crate::i18n::tr("AddStickersNotFound", "未找到贴纸"),
                );
                return true;
            }
            match StickerSetData::from_tdlib(update) {
                Some(data) if data.id == set_id => {
                    self.sticker_set.apply_set(set_id, rev, data);
                }
                _ => {
                    eprintln!("[sticker-set] getStickerSet {set_id} 解析失败");
                    self.sticker_set.fail_set(
                        set_id,
                        rev,
                        crate::i18n::tr("AddStickersNotFound", "未找到贴纸"),
                    );
                }
            }
            return true;
        }

        if let Some(rest) = extra.strip_prefix("sticker_dialog_change:") {
            let mut parts = rest.split(':');
            let set_id = parts.next().and_then(|value| value.parse::<i64>().ok());
            let install = parts.next().and_then(parse_bool);
            let (Some(set_id), Some(install)) = (set_id, install) else {
                return true;
            };
            if kind != "ok" {
                return true;
            }
            if self
                .sticker_set
                .data()
                .is_some_and(|data| data.id == set_id)
            {
                crate::ui::components::toast::success(crate::i18n::tr(
                    if install {
                        "AddStickersInstalled"
                    } else {
                        "StickersRemoved"
                    },
                    if install {
                        "已添加贴纸"
                    } else {
                        "已移除贴纸"
                    },
                ));
                self.reload_sticker_set(set_id);
            }
            return true;
        }

        if let Some(rest) = extra.strip_prefix("sticker_dialog_link:") {
            let mut parts = rest.split(':');
            let set_id = parts.next().and_then(|value| value.parse::<i64>().ok());
            let rev = parts.next().and_then(|value| value.parse::<u64>().ok());
            let purpose = parts.next().unwrap_or_default();
            let (Some(set_id), Some(rev)) = (set_id, rev) else {
                return true;
            };
            if !self.sticker_set.accepts_link(set_id, rev) {
                return true;
            }
            self.sticker_set.finish_link();
            let link = update
                .get("url")
                .and_then(Value::as_str)
                .or_else(|| update.get("link").and_then(Value::as_str))
                .filter(|link| !link.is_empty())
                .map(str::to_owned);
            let Some(link) = link else {
                eprintln!("[sticker-set] getInternalLink 回包没有链接：{extra}");
                crate::ui::components::toast::error(crate::i18n::tr_owned(
                    "own.appdata.couldn_t_get_the_sticker_pack_link",
                ));
                return true;
            };
            match purpose {
                "copy" => {
                    self.clipboard_pending.push(link);
                    crate::ui::components::toast::success(crate::i18n::tr_owned(
                        "own.common.copied",
                    ));
                }
                // 复用转发选择器：拿到 TDLib 现算的链接后，打开同一个「发送给…」页。
                "share" => self.p0_ui.open_share_link(link),
                _ => {}
            }
            return true;
        }

        if extra.starts_with("sticker_dialog_share_link:") {
            if kind == "message" {
                crate::ui::components::toast::success(crate::i18n::tr_owned("own.appdata.shared"));
            }
            return true;
        }

        false
    }

    fn reload_sticker_set(&mut self, set_id: i64) {
        let Some(key) = self.sticker_set.begin_reload() else {
            return;
        };
        if !self
            .queue
            .push(key, Priority::High, td::get_sticker_set(set_id))
        {
            self.sticker_set.set_busy(false);
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.the_request_queue_is_full_try_again_later",
            ));
        }
    }

    /// 贴纸包请求失败：按动作清状态并 toast（V3）。
    pub(crate) fn handle_sticker_set_error(&mut self, extra: &str, message: &str) {
        eprintln!("[sticker-set] {extra} 失败：{message}");
        if let Some(rest) = extra.strip_prefix("sticker_dialog_set:") {
            let mut parts = rest.split(':');
            let set_id = parts.next().and_then(|value| value.parse::<i64>().ok());
            let rev = parts.next().and_then(|value| value.parse::<u64>().ok());
            if let (Some(set_id), Some(rev)) = (set_id, rev) {
                self.sticker_set.fail_set(
                    set_id,
                    rev,
                    crate::i18n::tr_owned("own.appdata.couldn_t_load_sticker_pack"),
                );
            }
            crate::ui::components::toast::error(crate::i18n::tr_owned(
                "own.appdata.couldn_t_load_sticker_pack",
            ));
            return;
        }
        if extra.starts_with("sticker_dialog_change:") {
            self.sticker_set.set_busy(false);
            crate::ui::components::toast::error(format!(
                "{}：{message}",
                crate::i18n::tr_owned("own.appdata.failed_to_change_sticker_pack")
            ));
            return;
        }
        if extra.starts_with("sticker_dialog_link:") {
            self.sticker_set.finish_link();
            crate::ui::components::toast::error(format!(
                "{}：{message}",
                crate::i18n::tr_owned("own.appdata.couldn_t_get_the_sticker_pack_link")
            ));
            return;
        }
        if extra.starts_with("sticker_dialog_share_link:") {
            crate::ui::components::toast::error(format!(
                "{}：{message}",
                crate::i18n::tr_owned("own.appdata.sharing_failed")
            ));
        }
    }
}

fn parse_bool(value: &str) -> Option<bool> {
    match value {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}
