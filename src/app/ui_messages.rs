//! 消息区 / 话题侧栏区域：只保留业务状态与动作分发。
//!
//! 绘制全部在 crate::ui::pages::message_view；本文件负责：话题 / 置顶 / 搜索 / 历史分页的
//! TDLib 请求、阅读位置与滚动业务状态、动作 -> App 已有方法的映射。

use super::*;

use eframe::egui::{self, Ui};

use crate::store::models::{
    chat_header_subtitle, is_replies_bot_id, is_service_notifications_id, is_support_account,
    is_verification_codes_bot_id, ChatHeaderSubtitleInput, ChatKind, SecretChatState,
};
use crate::store::profile::{self as profile_store};
use crate::ui;
use crate::ui::components::icons::Icon;
use crate::ui::components::widgets;

/// 话题栏位置（App 的枚举 -> 组件枚举）。
fn placement_from_tag(
    position: super::topics::TopicTagPosition,
) -> ui::pages::message_view::TopicPlacement {
    use super::topics::TopicTagPosition;
    match position {
        TopicTagPosition::Left => ui::pages::message_view::TopicPlacement::Left,
        TopicTagPosition::Top => ui::pages::message_view::TopicPlacement::Top,
        TopicTagPosition::Bottom => ui::pages::message_view::TopicPlacement::Bottom,
    }
}

/// 置顶折叠条的消息预览：正文 / 媒体与文件说明都保留 formattedText 实体。
fn pinned_preview(
    message: &crate::store::message::MessageView,
) -> (String, Vec<crate::store::message::TextEntity>) {
    match &message.content {
        crate::store::message::MessageContent::Text(text) => (
            if text.text.is_empty() {
                message.content.kind().to_owned()
            } else {
                text.text.clone()
            },
            text.entities.clone(),
        ),
        crate::store::message::MessageContent::Media(media) if !media.caption.trim().is_empty() => {
            caption_preview(&message.text, &media.caption, &media.caption_entities)
        }
        crate::store::message::MessageContent::File(file) if !file.caption.trim().is_empty() => {
            caption_preview(&message.text, &file.caption, &file.caption_entities)
        }
        _ => (
            if message.text.is_empty() {
                message.content.kind().to_owned()
            } else {
                message.text.clone()
            },
            Vec::new(),
        ),
    }
}

fn caption_preview(
    label: &str,
    caption: &str,
    entities: &[crate::store::message::TextEntity],
) -> (String, Vec<crate::store::message::TextEntity>) {
    let prefix = if label.trim().is_empty() {
        String::new()
    } else {
        format!("{label} ")
    };
    let shift = prefix.encode_utf16().count() as i32;
    let mut shifted = entities.to_vec();
    for entity in &mut shifted {
        entity.offset = entity.offset.saturating_add(shift);
    }
    (format!("{prefix}{caption}"), shifted)
}

/// 秘密聊天底栏状态条文案。
///
/// - `Pending` 且秘密聊天由**本人**发起：`Strings.AwaitingEncryption`
///   （"Waiting for {0} to come online..."，`{0}` 是对方名字）
/// - `Pending` 由对方发起：`Strings.EncryptionProcessing`
/// - `Closed`：`Strings.EncryptionRejected`（"Secret chat canceled"）
/// - `Ready` / 未知（`None`）与非秘密聊天：没有状态条，照常画输入条
///
/// key 全部来自 / TDLib 语言包，不自造 key（§7.2）；本项目打包英文里缺
/// `EncryptionProcessing`，缺 key 时 `tr` 回退自有中文。
pub(crate) fn secret_chat_notice(
    kind: ChatKind,
    state: SecretChatState,
    is_outbound: bool,
    peer_name: &str,
) -> Option<String> {
    if kind != ChatKind::Secret {
        return None;
    }
    let text = match state {
        SecretChatState::Pending if is_outbound => {
            crate::i18n::tr("AwaitingEncryption", "等待 {0} 上线…").replace("{0}", peer_name)
        }
        SecretChatState::Pending => crate::i18n::tr("EncryptionProcessing", "EncryptionProcessing"),
        SecretChatState::Closed => crate::i18n::tr("EncryptionRejected", "秘密聊天已取消"),
        SecretChatState::Ready | SecretChatState::None => return None,
    };
    Some(text)
}

impl App {
    /// 置顶消息页（`ui::pages::pinned_page`）：整块替换消息区，返回 / 点选回会话页。
    ///
    /// 与线程页同一层；只读投影 `PinnedState`（不复制消息 Vec，见 H11），
    /// 动作回来后再改状态：返回只关页，点选走 `pinned_select`（关页 + 跳转）。
    pub(super) fn pinned_view_body(&mut self, ui: &mut Ui) {
        let Some(chat_id) = self.selected_chat else {
            self.pinned.page_open = false;
            return;
        };
        // 页面只对当前会话有效：切会话 / 关闭置顶栏后残留的开关当场回收。
        if !self.pinned.page_open || self.pinned.chat != Some(chat_id) {
            self.pinned.page_open = false;
            return;
        }
        self.request_member_tags(chat_id);
        let selected_kind = self.chat_by_id(chat_id).map(|item| item.kind);
        let member_tags = self.member_tags.get(chat_id).cloned();
        for message in self
            .pinned
            .messages
            .iter_mut()
            .chain(self.pinned.latest.iter_mut())
        {
            if let Some(kind) = selected_kind {
                super::member_tags::apply_member_tag(message, chat_id, kind, member_tags.as_ref());
                let observed = (message.sender_id > 0 && !message.sender_tag.is_empty())
                    .then(|| (message.sender_id, message.sender_tag.clone()));
                if let Some((sender_id, sender_tag)) = observed {
                    if let Some(tags) = self.member_tags.get_mut(chat_id) {
                        tags.observe_sender_tag(sender_id, &sender_tag);
                    }
                }
            } else {
                message.member_tag = None;
            }
        }
        let Some(item) = self.chat_by_id(chat_id) else {
            self.pinned.page_open = false;
            return;
        };
        // 标题 = 会话名，副标题 = 置顶数量
        // （`PinnedMessagesCount`；会话标题为空时退回 `PinnedMessages`）。
        let fallback_title = crate::i18n::tr("PinnedMessages", "PinnedMessage");
        let title = if item.title.is_empty() {
            fallback_title.as_str()
        } else {
            item.title.as_str()
        };
        let count = self.pinned.messages.len().max(self.pinned.total_count);
        let count_text =
            crate::i18n::tr_plural("PinnedMessagesCount", "{0} 条置顶消息", count as i64);
        let kind = item.kind;
        let show_names = !matches!(
            kind,
            ChatKind::Private | ChatKind::Bot | ChatKind::Saved | ChatKind::Secret
        );
        let opts = ui::pages::message::RowOpts {
            show_sender_name: show_names,
            // 服务消息「已加入群组」三档文案：与消息区同一判定。
            supergroup_chat: item.supergroup_id.is_some() && kind != ChatKind::Channel,
            self_user_id: self.self_user_id.unwrap_or(0),
            channel_chat: kind == ChatKind::Channel,
            show_sender_avatar: self.membership.shows_sender_avatar(item),
            // 私聊 / 机器人 / 收藏夹不占头像列（`showAvatarColumn` 同一口径）。
            show_avatar_column: show_names,
            avatar_radius: self.settings.avatar_radius,
            bubble_radius: self.settings.appearance_extra.message_corner_radius(),
            bubble_symmetrical: self.settings.appearance_extra.message_corner_symmetrical,
            metrics: crate::ui::pages::message::BubbleMetrics {
                text: self.settings.appearance_extra.message_font_size() as f32,
                scale: self.settings.appearance_extra.message_scale_pct() as f32 / 100.0,
                media: self.settings.appearance_extra.media_scale_pct() as f32 / 100.0,
            },
            // 置顶页不是会话历史：评论区入口与壁纸卡按钮都不出。
            comments_allowed: false,
            chat_background_id: 0,
            private_chat: false,
            secret_chat: kind == ChatKind::Secret,
            peer_set_chat_background: true,
            always_show_sender_name: false,
        };
        // 页头复用消息页页头组件：同一套几何 / 头像 / 按钮，副标题换成置顶数量；
        // 搜索 / 更多 / 头像三个入口各接自己的真实动作（V2）。
        let connection = self.connection.status_text();
        let (outcome, profile_data) = {
            let header = ui::pages::message::header::HeaderInfo {
                title,
                subtitle: &count_text,
                connection: connection.as_deref(),
                accent: item.accent,
                online: false,
                deleted: item.deleted,
                kind,
                avatar_radius: self.settings.avatar_radius,
                photo: item.photo.as_ref(),
                topic_avatar: None,
                left_inset: 0.0,
                // 置顶页是整个会话的置顶列表，不是话题页：不出话题侧栏开关。
                topic_button: false,
                topic_button_active: false,
                thread: false,
            };
            let menu = self.chat_menu_state(chat_id);
            let data = crate::ui::pages::pinned_page::PinnedPageData {
                chat_id,
                generation: self.pinned.page_generation,
                header,
                messages: &self.pinned.messages,
                loading: self.pinned.loading,
                opts,
                menu,
            };
            (
                crate::ui::pages::pinned_page::show(ui, &data),
                crate::store::profile::for_chat(item),
            )
        };
        // 顶栏「更多」菜单被点的条目：与消息页同一条链路（面板在页面里画，动作在这里分发）。
        for action in crate::ui::pages::message::header_menu::take_pending() {
            self.dispatch_chat_header_menu(ui, action);
        }
        self.draw_chat_menu_confirm(ui.ctx());
        match outcome {
            crate::ui::pages::pinned_page::PinnedPageOutcome::None => {}
            crate::ui::pages::pinned_page::PinnedPageOutcome::Back => {
                self.request_page_transition(
                    crate::ui::layout::page_transition::Direction::Back,
                    |app| app.pinned_close_page(),
                );
            }
            crate::ui::pages::pinned_page::PinnedPageOutcome::Select(id) => {
                self.request_page_transition(
                    crate::ui::layout::page_transition::Direction::Back,
                    move |app| app.pinned_select(id),
                );
            }
            crate::ui::pages::pinned_page::PinnedPageOutcome::Search => {
                // 置顶页没有自己的搜索条：关页后用会话页的消息搜索。
                self.request_page_transition(
                    crate::ui::layout::page_transition::Direction::Back,
                    move |app| {
                        app.pinned_close_page();
                        app.message_detail.search.open(Some(chat_id));
                    },
                );
            }
            crate::ui::pages::pinned_page::PinnedPageOutcome::OpenProfile => {
                self.open_profile(profile_data);
            }
        }
    }

    pub(crate) fn message_view_body(&mut self, ui: &mut Ui) {
        if !matches!(self.route, Route::Chats | Route::Archived) {
            return;
        }
        let Some(chat_id) = self.selected_chat else {
            widgets::placeholder(
                ui,
                Icon::Chat,
                &crate::i18n::tr("StartMessaging", "StartMessaging"),
                "own.appdata.select_a_chat_on_the_left",
            );
            return;
        };
        // 置顶消息页 / 频道评论线程都是消息区内的二级视图：进入后整块替换会话页。
        if self.pinned.page_open {
            self.pinned_view_body(ui);
            return;
        }
        if self.thread_active() {
            self.thread_view_body(ui);
            return;
        }
        // 每帧最多一次的增量元信息补全（发送者名 / 头像、引用预览、转发来源）：
        // 消息加载 / 更新只标脏，真正的解析集中到这一帧做一次，不再每条 update 都整表重算。
        self.request_member_tags(chat_id);
        self.refresh_message_meta();
        // 双勾：按 TDLib 的 outbox 已读边界刷新（对方读了要当场变成两个勾）。
        self.refresh_outbox_read_state();
        let Some(item) = self.chat_by_id(chat_id).cloned() else {
            widgets::spinner(ui, 28.0);
            return;
        };
        // 可切换发送身份的会话（群内以频道身份发言）把身份列表拉回来。
        // 放在每帧入口而不是 open_chat：切会话时 chat 数据可能比打开动作晚到，
        // 那时 message_sender_id 还没有值；request_chat_senders 自身按会话去重，转发无成本。
        self.request_chat_senders(chat_id);
        // 话题：解析展示形态（tag / sidebar / list）、确保话题列表在拉，再取详情头部。
        self.maintain_topics();
        let topic_mode = self.topic_mode(chat_id);
        let topic_header = self.topic_header();
        let topic_item = self.topic_current_item(chat_id);
        let title = topic_header
            .as_ref()
            .map(|header| header.title.clone())
            .unwrap_or_else(|| item.title.clone());
        let kind = item.kind;
        let accent = item.accent;
        let online = item.online;
        let typing = item.typing;
        // `showSenderName`：`chatTypePrivate` 不出名字行。TDLib 里机器人私聊
        // 也是 `chatTypePrivate`，本项目的 `ChatKind::Bot` 只是给筛选器分类用的，
        // 所以必须和 Private 一样不出名字行（否则机器人会话会顶一行「对方是谁」）。
        let show_names = !matches!(
            kind,
            ChatKind::Private | ChatKind::Bot | ChatKind::Saved | ChatKind::Secret
        );
        // 频道是否开启署名（`supergroup.show_message_sender`）：未开启的频道贴文
        // 不显示发送者头像。
        let show_sender_avatar = self.membership.shows_sender_avatar(&item);
        // 频道私信群（supergroup.is_direct_messages_group）：TDLib 里它是普通超级群，
        // 直接看 kind 会显示「群组」（en: Direct Messages / zh: 私信）。
        let direct_messages = item
            .supergroup_id
            .and_then(|id| self.membership.supergroup(id))
            .map(|info| info.is_direct_messages_group)
            .unwrap_or(false);
        let member_count = item
            .supergroup_id
            .and_then(|id| self.membership.supergroup(id))
            .map(|info| info.member_count)
            .or_else(|| {
                item.basic_group_id
                    .and_then(|id| self.membership.basic_group(id))
                    .map(|info| info.member_count)
            })
            .filter(|count| *count > 0);
        let basic_group_left = self.membership.basic_group_left(&item);
        // 官方服务通知 / Replies / Verification bot 按 chat_id 或 user_id 直接判定：
        // 不依赖 self.users 是否已缓存该 user（42777 未缓存时也必须显示「服务通知」）。
        let configured_service_id = self
            .server
            .option_i64("telegram_service_notifications_chat_id")
            .filter(|id| *id != 0);
        let is_service_notifications = is_service_notifications_id(chat_id, configured_service_id)
            || item
                .user_id
                .is_some_and(|id| is_service_notifications_id(id, configured_service_id));
        let configured_replies_bot = self.server.option_i64("replies_bot_chat_id");
        let is_replies_bot = is_replies_bot_id(chat_id, configured_replies_bot)
            || item
                .user_id
                .is_some_and(|id| is_replies_bot_id(id, configured_replies_bot));
        let configured_verification_bot = self.server.option_i64("verification_codes_bot_chat_id");
        let is_verification_codes_bot =
            is_verification_codes_bot_id(chat_id, configured_verification_bot)
                || item.user_id.is_some_and(|id| {
                    is_verification_codes_bot_id(id, configured_verification_bot)
                });
        // 与 Unigram + Telegram-Android 一致：私聊 / 秘密聊天 / bot 的副标题走
        // UserInfo::status_text（官方服务通知、客服、bot DAU / 类型优先于在线与最后在线时间）。
        let now = crate::store::models::unix_now();
        let cached_user = item.user_id.and_then(|id| self.users.get(&id));
        let user_loading = cached_user.is_some_and(|user| user.needs_fetch);
        let user_status = cached_user
            .filter(|user| !user.needs_fetch)
            .map(|user| user.status_text(now))
            .or_else(|| {
                item.user_id
                    .filter(|id| is_support_account(*id, false))
                    .map(|_| crate::i18n::tr("SupportStatus", "support"))
            })
            .or_else(|| {
                (!user_loading && !item.status_text.is_empty()).then(|| item.status_text.clone())
            });
        // 自己的私聊就是 Saved Messages（chatId == myId），即使 ChatStore 还没来得及
        // 把 kind 纠正成 Saved，也按 Unigram 置空副标题。
        let subtitle_kind = if kind == ChatKind::Saved || self.self_user_id == Some(chat_id) {
            ChatKind::Saved
        } else {
            kind
        };
        let subtitle = chat_header_subtitle(ChatHeaderSubtitleInput {
            kind: subtitle_kind,
            typing,
            boot_error: self.boot_error.as_deref(),
            direct_messages_group: direct_messages,
            member_count,
            online_member_count: item.online_member_count,
            basic_group_left,
            user_status: user_status.as_deref(),
            is_service_notifications,
            is_replies_bot,
            is_verification_codes_bot,
        });
        // 话题详情：副标题显示所属会话标题（ChatDetailHeader 的 topic 分支）。
        let subtitle = topic_header
            .as_ref()
            .map(|header| header.subtitle.clone())
            .unwrap_or(subtitle);
        let profile_data = profile_store::for_chat(&item);
        // 打开会话后恢复 AI 活动条（历史 / 中断现场只在该聊天首次进入时铺一次）。
        self.ai_hydrate_turn(chat_id);
        // 截图调试钩子（debug 构建，H8：release 不编译）。
        #[cfg(debug_assertions)]
        self.ai_debug_hooks(chat_id);

        // 消息容器的矩形（ChatDetail 的 messagesContainer absolute inset-0）：
        // 页头 / 置顶卡 / 输入条都浮在它上面，滚动时消息从它们背后穿过。
        let pane = ui.available_rect_before_wrap();
        // 话题数据快照（话题栏 / 侧边栏共用；列表项克隆一份，避免与 &mut self 冲突）。
        let topic_items: Vec<crate::store::topics::TopicItem> = self
            .topic_list(chat_id)
            .map(|list| list.items.clone())
            .unwrap_or_default();
        let topic_loading = self
            .topic_list(chat_id)
            .map(|list| list.loading)
            .unwrap_or(false);
        let topic_loaded = self
            .topic_list(chat_id)
            .map(|list| list.loaded)
            .unwrap_or(false);
        let topic_active = self
            .topics
            .current
            .filter(|topic| topic.chat_id == chat_id)
            .map(|topic| topic.id);
        let tag_position = self.topics.tag_position;
        let placement = placement_from_tag(tag_position);
        // 话题栏只属于 Tag 布局（论坛群 / 受管理私信群）：非话题会话不能出现切换钮。
        let tag_island = topic_mode.mode == crate::store::topics::TopicMode::Tag;
        let tag_left = tag_island && placement == ui::pages::message_view::TopicPlacement::Left;
        let tag_top = tag_island && placement == ui::pages::message_view::TopicPlacement::Top;
        let tag_bottom = tag_island && placement == ui::pages::message_view::TopicPlacement::Bottom;
        let topic_sidebar_layout = topic_mode.mode == crate::store::topics::TopicMode::Sidebar;
        let composer = &self.chat_actions.composer;
        let (mode, message_id) = if let Some(id) = composer.editing {
            (ui::pages::message::input::ComposerMode::Edit, Some(id))
        } else if let Some(id) = composer.reply_to {
            (ui::pages::message::input::ComposerMode::Reply, Some(id))
        } else {
            (ui::pages::message::input::ComposerMode::Compose, None)
        };
        // 编辑横幅：媒体说明编辑时带缩略图与媒体类型占位（与回复条同几何，左侧显示
        // 被编辑消息的小图）；
        // 回复条保持原逻辑（只有正文预览）。
        let editing_message = composer
            .editing
            .and_then(|id| self.messages.iter().find(|message| message.id == id));
        let edit_banner = editing_message.and_then(crate::store::message::edit_banner);
        let reply_quote = composer
            .reply_quote
            .as_ref()
            .map(|quote| quote.text.clone());
        let reply_poll_option = composer
            .reply_poll_option
            .as_ref()
            .map(|option| option.text.clone());
        // 输入栏回复头与消息内回复块共用对端强调色 / 底纹。
        // 只取标量，不把 messages 的借用带到后面的可变借用。
        let (reply_accent, reply_background_emoji) =
            if mode == ui::pages::message::input::ComposerMode::Reply {
                message_id
                    .and_then(|id| self.messages.iter().find(|message| message.id == id))
                    .map(|message| (Some(message.accent), message.background_emoji))
                    .unwrap_or((None, None))
            } else {
                (None, None)
            };
        let preview = editing_message
            .map(|message| {
                let text = message.content.edit_text();
                if !text.trim().is_empty() {
                    text.to_string()
                } else if message.text.is_empty() {
                    message.content.kind().to_string()
                } else {
                    message.text.clone()
                }
            })
            .or_else(|| reply_poll_option)
            .or_else(|| reply_quote)
            .or_else(|| {
                message_id
                    .and_then(|id| self.messages.iter().find(|message| message.id == id))
                    .map(|message| {
                        if message.text.is_empty() {
                            message.content.kind().to_string()
                        } else {
                            message.text.clone()
                        }
                    })
            })
            .unwrap_or_default();
        // 附件菜单七项的可见性：V1 的单一判定函数（SendRights::attach），UI 只在为真时渲染。
        let attach_rights = match self.composer_send_rights(chat_id) {
            Some(rights) => rights.attach(),
            // 会话已经不在 store 里（切账户瞬间）：菜单一项都不显示，不误放入口。
            None => crate::store::permissions::AttachRights {
                photo: false,
                file: false,
                music: false,
                checklist: false,
                poll: false,
                contact: false,
                location: false,
            },
        };
        // 托盘数据本帧借出，画完立刻还回（mem::take，不整表 clone）。
        let attachments = std::mem::take(&mut self.chat_actions.composer_attachments.items);
        let input_context = ui::pages::message::input::InputContext {
            mode,
            message_id,
            preview,
            reply_accent,
            reply_background_emoji,
            edit_banner: edit_banner.as_ref(),
            // 托盘只读：本帧先用 take 借出，画完还回，不每帧克隆整份附件列表（H11）。
            attachments: &attachments,
            attachments_selected: self.chat_actions.composer_attachments.selected,
            attach_menu_open: self.chat_actions.composer.attach_menu_open,
            attach_rights,
            // 清单需要 Premium 且当前不是：菜单上画锁，点了给 PremiumRequired。
            premium_locked: !self.composer_premium(),
            placeholder: None,
            sender: item.message_sender_id,
            senders: self.composer_sender_entries(chat_id),
            formats: self.draft_formats.formats().to_vec(),
            emoji_spans: self.draft_emoji_spans(),
            session_key: chat_id
                .wrapping_mul(1_000_003)
                .wrapping_add(message_id.unwrap_or(0))
                .wrapping_add(match mode {
                    ui::pages::message::input::ComposerMode::Compose => 0,
                    ui::pages::message::input::ComposerMode::Reply => 1,
                    ui::pages::message::input::ComposerMode::Edit => 2,
                }),
            formatting: true,
            emoji_picker_open: self.mobile_picker_layout(ui.ctx())
                && matches!(
                    self.emoji_picker.as_ref().map(|picker| picker.host),
                    Some(ui::overlays::emoji_picker::Host::Composer)
                ),
            picker_open: self.composer_picker_open(),
        };
        let show_ai_switch = self.settings.ai_extra.switch_button;
        // AI 输入框模式：普通输入条换成 ai_input 组件，预留高度用它自己的实际值。
        let ai_mode = self.ai_composer_active();
        // 成员底栏（加入 / 静音 / 限制说明）：显示时顶掉输入条，消息区按它的 88pt 收窄。
        self.tick_membership();
        // 机器人 start 链接：TDLib 判定 autostart=false 时先不发送；会话底部显示
        // START 按钮，点击后才调用 sendBotStartMessage。
        let bot_start_bar = self.bot_start_bar_data(&item);
        // AI 输入框优先（showAiInput 排在成员操作前面）：只读频道也能切 AI
        // 切过去之后底栏让位给 AI 输入条。
        let membership_bar = if ai_mode {
            // 待启动机器人没有对话、不能输入，START 按钮优先于 AI 输入框。
            bot_start_bar
        } else {
            self.membership_bar_data(&item).or(bot_start_bar)
        };
        // 受管理的频道私信群、未选话题：输入条位置显示「请选择一个话题」提示。
        let dm_blocked = topic_mode.dm_needs_topic() && self.topics.current.is_none();
        // 秘密聊天底栏加密状态（Pending / Closed 顶掉输入条）：文案在这里生成，
        // 组件只负责画（§5.1）。对方名字优先取 users 表（备注名 / 全名），
        // 没到就退回会话标题（私密聊天标题就是对方名字）。
        let secret_notice = {
            let peer = item
                .user_id
                .and_then(|user_id| self.users.get(&user_id))
                .map(crate::store::models::UserInfo::display)
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| item.title.clone());
            secret_chat_notice(
                kind,
                item.secret_chat_state,
                item.secret_chat_is_outbound,
                &peer,
            )
        };

        let target = self.message_detail.jump_state.target;
        if let Some(id) = target {
            if !self.message_detail.initial_pending
                && !self.messages.iter().any(|message| message.id == id)
                && !self.mock
            {
                self.load_message_slice(id);
            }
        }
        let pending = self.history.pending;
        let has_more = self.history.has_more;
        let has_more_newer = self.history.has_more_newer;
        let messages_loaded = self.messages_loaded;
        let preview_skeleton =
            cfg!(debug_assertions) && std::env::var_os("TD_CHAT_SKELETON").is_some();
        let initial_loading = preview_skeleton
            || ui::pages::message::skeleton::should_show(
                self.message_detail.initial_pending,
                self.messages.is_empty(),
                messages_loaded,
            );
        // 本地缓存首包通常一两帧就到：骨架带 140ms 淡入，立刻画出来只会闪一下。
        // 只有“还没有任何消息且已等过一小段”时才画；定位布局本身仍由 initial_loading
        // 管，两者拆开；消息已回到窗口时，骨架不与真实内容同屏。
        let show_skeleton = preview_skeleton
            || (self.messages.is_empty()
                && !messages_loaded
                && self.clock - self.message_detail.initial_started
                    >= super::INITIAL_SKELETON_DELAY_SECS);
        let skeleton_fade_key = chat_id as u64 ^ self.message_detail.initial_started.to_bits();
        #[cfg(debug_assertions)]
        self.ai_translate_debug_seed(chat_id);
        // 每帧全量 clone 一份消息列表（含正文 / 实体 / 回应）在长会话里是纯粹的浪费；
        // 这里先把列表移出来给绘制组件借用，画完立刻放回。
        let messages = std::mem::take(&mut self.messages);
        if (self.message_detail.initial_pending || self.message_detail.pending_unread)
            && !messages.is_empty()
            && item.unread > 0
        {
            let ids = messages
                .iter()
                .map(|message| message.id)
                .collect::<Vec<_>>();
            self.message_detail.jump_state.unread = ui::pages::message::jump::unread_marker(
                &ids,
                self.chats.last_read_inbox_message_id(chat_id).unwrap_or(0),
                item.unread as usize,
            );
        }
        let unread = self.message_detail.jump_state.unread;
        // 打开会话的首次定位：有未读就定位到第一条未读。
        // 未读分隔要等消息回来才算得出来，所以在这里把「待定位未读」转成普通跳转目标；
        // 目标行画出来之后按顶部对齐再滚一次（不做跳转高亮），见组件的 target_rect 分支。
        let unread_jump = if self.message_detail.pending_unread && target.is_none() {
            unread.map(|marker| marker.before_message_id)
        } else {
            None
        };
        if unread_jump.is_some() {
            self.message_detail.jump_target_since = Some(self.clock);
        }
        let initial_pending = self.message_detail.initial_pending;
        let initial_position = self.message_detail.initial_position;
        let initial_target = initial_position.and_then(|position| {
            messages
                .iter()
                .find(|message| message.id >= position.message_id)
                .or_else(|| messages.last())
                .map(|message| message.id)
        });
        let target = target.or(unread_jump).or(if initial_pending {
            initial_target
        } else {
            None
        });
        let measure_focus = target.or_else(|| {
            initial_pending
                .then(|| messages.last().map(|message| message.id))
                .flatten()
        });
        // TON 转账出账时 TDLib 不给收款人：私聊里用会话标题 / 头像当对方。
        ui::pages::message::ton_transfer::set_chat_context(
            ui,
            &item.title,
            matches!(kind, ChatKind::Private | ChatKind::Secret),
            item.photo.clone(),
            item.accent,
        );
        // 服务消息的自我加入文案要 分频道 /
        // 超级群 / 普通群三档，并区分「我」与「别人」；这里把会话类型与当前
        // 账号 id 一并交给绘制层（内容部件本身拿不到 chat.type / MyId）。
        let supergroup_chat = item.supergroup_id.is_some() && kind != ChatKind::Channel;
        // 壁纸卡片按钮的上下文（`item` 是借用，先取出来再构造 RowOpts）。
        let chat_background_id = item.background_id();
        let peer_set_chat_background = self.peer_set_chat_background(chat_id);
        let opts = ui::pages::message::RowOpts {
            show_sender_name: show_names,
            supergroup_chat,
            self_user_id: self.self_user_id.unwrap_or(0),
            channel_chat: kind == ChatKind::Channel,
            show_sender_avatar,
            // `showAvatarColumn`：私聊 / 机器人 / 收藏夹不占头像列
            // （`chatTypePrivate` 直接 false；收藏夹的对端只有自己）。
            show_avatar_column: !matches!(
                kind,
                ChatKind::Private | ChatKind::Bot | ChatKind::Saved | ChatKind::Secret
            ),
            avatar_radius: self.settings.avatar_radius,
            bubble_radius: self.settings.appearance_extra.message_corner_radius(),
            bubble_symmetrical: self.settings.appearance_extra.message_corner_symmetrical,
            metrics: crate::ui::pages::message::BubbleMetrics {
                text: self.settings.appearance_extra.message_font_size() as f32,
                scale: self.settings.appearance_extra.message_scale_pct() as f32 / 100.0,
                media: self.settings.appearance_extra.media_scale_pct() as f32 / 100.0,
            },
            comments_allowed: self.chat_has_comments(chat_id),
            // 壁纸卡片按钮：会话当前背景 id + 是否私聊 + 对方是否允许设背景。
            chat_background_id,
            private_chat: matches!(kind, ChatKind::Private | ChatKind::Secret),
            secret_chat: kind == ChatKind::Secret,
            peer_set_chat_background,
            always_show_sender_name: false,
        };
        let ctx = ui.ctx().clone();
        let selected_chat = self.selected_chat;
        let highlight = self.message_detail.jump_state.highlight_message;
        // 用户主动滚动要能打断「一键到底」请求，否则请求会把滚轮手势拽回底部。
        if ui.input(|input| {
            input.raw.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::MouseWheel { delta, .. } if delta.y.abs() > 0.01
                )
            })
        }) {
            self.message_detail.force_bottom = false;
            self.message_detail.force_bottom_at = None;
            self.message_detail.force_bottom_settle = 0;
            self.message_detail.bottom_content_height = 0.0;
        }
        let force_bottom = self.message_detail.force_bottom;
        // 只有真正贴到末尾（误差 0.5pt 内）才算：「24pt 容差内」egui 不认为已贴底，
        // 若此时也关掉锚定，内容一长高消息就会上下漂。
        // 窗口还缺更新消息时，几何末尾只是「已加载窗口底部」，不是会话末尾：
        // 不能把它当实时贴底，否则补一页新消息后会被 egui 拽到新底、继续连翻并
        // 把途中可见消息全报已读。滚动到底只负责触发补页，视口留在原处。
        let at_end = !has_more_newer
            && (self.message_detail.max_scroll - self.message_detail.scroll_offset).abs() <= 0.5;
        // 摘要刚展开 / 收起的几帧暂停贴底：内容高度一变，贴底会把整段内容往上拽，
        // 点了摘要的那条消息就「跳」了（summary_anchor 记录它原来的屏幕位置）。
        let summary_hold = if self.message_detail.summary_anchor_frames > 0 {
            self.message_detail.summary_anchor
        } else {
            None
        };
        let history_page_merged = std::mem::take(&mut self.message_detail.history_page_merged);
        if summary_hold.is_some() {
            self.message_detail.summary_anchor_frames =
                self.message_detail.summary_anchor_frames.saturating_sub(1);
            if self.message_detail.summary_anchor_frames == 0 {
                self.message_detail.summary_anchor = None;
            }
        }
        let stick_to_bottom =
            target.is_none() && (force_bottom || at_end) && summary_hold.is_none();
        // 翻译展示层：把当前会话的译文快照交给消息气泡（弹窗 / 附加块 / 原位替换）。
        // 自动译文还要过当前 CanTranslate 门控：语言识别失效 / 不翻译语言 / 目标语言
        // 改变后，旧结果不能继续显示。手动右键翻译不受这个门控影响。
        let auto_translation_active = self
            .selected_chat
            .is_some_and(|chat_id| self.chat_translate_enabled(chat_id));
        let translated_auto = &self.chat_actions.translated_auto;
        let translation_overlay = crate::ui::pages::message::translation::TranslationOverlay {
            mode: self.settings.translate.mode.min(2),
            target_label: self.settings.translate.target_label().to_string(),
            entries: self
                .chat_actions
                .translated
                .iter()
                .filter(|((chat_id, message_id), _)| {
                    Some(*chat_id) == self.selected_chat
                        && (auto_translation_active
                            || !translated_auto.contains(&(*chat_id, *message_id)))
                })
                .map(|((chat_id, message_id), text)| {
                    (
                        *message_id,
                        text.clone(),
                        self.chat_actions
                            .translated_by
                            .get(&(*chat_id, *message_id))
                            .copied(),
                    )
                })
                .collect(),
        };
        crate::ui::pages::message::translation::set(ui.ctx(), translation_overlay);
        // 摘要展示层：当前会话的摘要快照（气泡外按钮 / 摘要头 / 正文替换共用）。
        let summary_overlay = crate::ui::pages::message::summary::SummaryOverlay {
            entries: self
                .selected_chat
                .map(|chat_id| self.summaries.snapshot(chat_id))
                .unwrap_or_default(),
        };
        crate::ui::pages::message::summary::set(ui.ctx(), summary_overlay);

        // 置顶栏数据（与消息列表一样按本帧快照投影一次）。
        // 只读投影：不整表复制 Vec<MessageView>（H11）。
        let pinned_current = self
            .pinned
            .current
            .and_then(|id| self.pinned.messages.iter().find(|message| message.id == id))
            .or(self.pinned.latest.as_ref());
        // 只有一个可显示按钮时折叠态才出胶囊，
        // 点击与消息气泡里的内联键盘走同一套动作。
        let pinned_button = pinned_current
            .filter(|message| message.inline_keyboard_button.is_some())
            .and_then(|message| {
                message
                    .inline_keyboard
                    .iter()
                    .flatten()
                    .find(|button| !button.text.trim().is_empty())
            })
            .cloned();
        let pinned_current_id = pinned_current.map(|message| message.id);
        let preview_pinned_loading =
            cfg!(debug_assertions) && std::env::var_os("TD_PINNED_LOADING").is_some();
        let pinned_count = self.pinned.messages.len().max(self.pinned.total_count).max(
            if self.pinned.latest.is_some() || preview_pinned_loading {
                1
            } else {
                0
            },
        );
        let current_index = self.pinned.current.and_then(|id| {
            self.pinned
                .messages
                .iter()
                .position(|message| message.id == id)
        });
        // 预览文案与实体必须作为同一份帧快照保留到绘制结束（置顶栏借用）。
        let (pinned_text, pinned_entities) = pinned_current.map(pinned_preview).unwrap_or_default();
        let pinned_data = ui::pages::message::pinned::PinnedBarData {
            count: pinned_count,
            loading: self.pinned.loading || preview_pinned_loading,
            current_index,
            preview: &pinned_text,
            preview_entities: &pinned_entities,
            button: pinned_button.as_ref(),
        };
        // 置顶条在对话页始终是 bare 形态，外层是 rounded-xl 玻璃卡；音乐入口贴在其下，
        // 两者间 border-t（gray-100/50）。
        let music = self
            .music_player
            .as_ref()
            .filter(|player| player.current().is_some())
            .map(|_| crate::ui::pages::music_player::MusicEntryData {
                style: crate::ui::pages::music_player::MusicEntryStyle::Bare,
            });
        // 置顶/播放器/全部翻译栏共用一张顶部玻璃卡。
        let translate_label = self.settings.translate.target_label().to_string();
        let translate_detected = self
            .ai
            .chat_language
            .get(&chat_id)
            .and_then(|probe| probe.language.clone());
        let translate_visible = self.chat_translate_bar_visible(chat_id);
        let translate_active = self.chat_translate_enabled(chat_id);
        let translate_menu_open = self.ai.chat_translate_menu_open == Some(chat_id);
        let translate_target = self.settings.translate.target;
        let translate = translate_visible.then(|| {
            crate::ui::components::chat_translate_bar::ChatTranslateBarData {
                translating: translate_active,
                target_label: &translate_label,
                menu_open: translate_menu_open,
                target: translate_target,
                detected_language: translate_detected.as_deref(),
            }
        });
        let ai_composer_height = self.ai_composer_height();
        let ai_strip_height = self.ai_strip_reserved_height(chat_id);

        // 消息搜索的防抖提交 / 结果接收（真正的 TDLib 请求在动作分发后发生）。
        if self
            .message_detail
            .search_due_at
            .is_some_and(|at| self.clock >= at)
        {
            self.message_detail.search_due_at = None;
            let query = self.message_detail.search.query.clone();
            if self.message_detail.search.mode
                == crate::ui::pages::message::search::SearchMode::Members
            {
                self.request_search_members(chat_id, &query);
            } else {
                if self.message_detail.search.submit() {
                    self.search_messages(&query, Some(chat_id));
                    self.message_detail
                        .search
                        .set_generation(self.chat_actions.search.generation);
                }
            }
        }
        // 回包还没到（链路上仍有请求在飞）时不写结果：否则会用「空结果」覆盖刚提交的
        // 查询，界面在结果到达前先闪一条「无结果」。pending 才是这期间的真实状态。
        if self.message_detail.search.open && !self.chat_actions.search.pending {
            let generation = self.chat_actions.search.generation;
            let query = self.chat_actions.search.query.clone();
            let sender = self.chat_actions.search.sender;
            let results = self
                .chat_actions
                .search
                .results
                .iter()
                .map(|message| {
                    // 结果快照不走消息行的整表补全：发送者按会话 / 用户缓存现查，
                    // 别把 messageSenderChat 的占位「对方」直接端上桌。
                    let (sender, photo, accent, deleted) = self.search_sender_meta(message);
                    ui::pages::message::search::SearchRow {
                        message_id: message.id,
                        text: if message.text.is_empty() {
                            // 媒体 / 文件的命中词通常在 caption 里：预览优先用正文摘要，
                            // 只有摘要也为空时才退回「[图片]」这类类型标签。
                            let plain = message.content.plain_text();
                            if plain.is_empty() {
                                message.content.kind().to_owned()
                            } else {
                                plain.to_owned()
                            }
                        } else {
                            message.text.clone()
                        },
                        sender,
                        date: message.date,
                        accent,
                        photo,
                        deleted,
                    }
                })
                .collect();
            self.message_detail
                .search
                .accept_results(generation, &query, sender, results);
        }

        // UI 状态借给组件（画完原样还回，组件不持有 App）。
        let previous_draft = self.draft.clone();
        let mut draft = std::mem::take(&mut self.draft);
        let mut search = std::mem::take(&mut self.message_detail.search);
        let mut jump = std::mem::take(&mut self.message_detail.jump_state);
        let mut rows = std::mem::take(&mut self.message_detail.rows);
        let mut sidebar_open = std::mem::take(&mut self.topics.sidebar_open);
        let account_id = self.accounts.active_id().to_string();
        let avatar_radius = self.settings.avatar_radius;
        let online_final = online && matches!(kind, ChatKind::Private);
        let topic_button = topic_sidebar_layout;
        let unread_total = item.unread.max(0) as usize;
        let previous_top_card = self.message_detail.top_card_rect;
        let top_inset = self.message_detail.top_inset;
        // AI 输入框引用预览的显示名（消息列表已移到本地 messages）。
        let ai_quote = self.ai_quote_name(&messages);
        let mut ai_config = crate::ui::components::ai_input::composer_config(
            &self.settings.ai_extra,
            chat_id,
            ai_quote,
        );
        ai_config.busy = self.ai.busy(chat_id);
        // 上下文用量行：与旧内联实现一致，没有活动会话 / 正在跑时不画。
        let ai_context = if chat_id != 0 && !ai_config.busy {
            self.ai_context_info_data(chat_id)
        } else {
            None
        };
        // AI 输入框 / 活动条数据：只有会画它们的输入条分支才构造（条件与组件内一致）。
        let ai_input_data = if ai_mode && membership_bar.is_none() && !dm_blocked {
            Some(crate::ui::components::ai_input::AiComposerData {
                config: ai_config,
                context: ai_context,
            })
        } else {
            None
        };
        let ai_strip_parts =
            if ai_mode && membership_bar.is_none() && !dm_blocked && self.ai_strip_visible(chat_id)
            {
                Some((
                    self.ai_strip_entries(chat_id),
                    self.ai_strip_approval(chat_id),
                ))
            } else {
                None
            };
        let ai_strip_data = ai_strip_parts.as_ref().map(|(entries, approval)| {
            crate::ui::components::ai_activity_strip::AiStripData {
                entries,
                approval: approval.as_ref(),
                busy: self.ai.busy(chat_id),
                collapse_tool_calls: self.settings.ai_extra.collapse_tool_calls,
            }
        });
        let profile_data_for_action = profile_data.clone();

        // 顶栏「更多」菜单的判定状态（会话类型 / 权限 / 静音 / 未读…）：绘制前登记，
        // 页面里的「更多」按钮与菜单面板都读这一份（切会话时 header_menu 会自动收起旧菜单）。
        self.sync_chat_header_menu(ui, chat_id);
        let chat_menu = self.chat_menu_state(chat_id);
        // 右键菜单权限：回应权限按会话权限判定；消息能力按已缓存的 getMessageProperties。
        // 借用拆开：先做只读快照，hook 里不再借 self（H11）。
        // 只预取两个可 Copy 的标量，**不要每帧对每条消息算一遍权限**：
        // 那样一屏几十条消息 × 60fps 就是每秒几千次判定。真正的 `message_menu_rights`
        // 只在右键那一下调用。
        let mut p0_prefetch_properties: Vec<(i64, i64)> = Vec::new();
        let menu_reactions_allowed = self.chat_reactions_allowed(selected_chat);
        let menu_can_react = self.can_react_in_chat(selected_chat);
        // 消息属性是 `(chat_id, message_id) → MessageProps` 的查表结果，按需克隆本条即可。
        let menu_props_source = self.message_menu_props.clone();
        let menu_emoji_source = self.message_reactions_available.clone();
        let menu_recent_emoji = self.settings.emoji.recent.clone();
        let menu_mock = self.mock;
        // 开发者「复制消息 JSON」开关：闭包里还要读 self，先取成标量，别把整份 settings 借进去（H11）。
        let menu_copy_json = self.settings.debug_copy_json();
        // 陌生人操作栏 / 账号信息卡：必须在拆出 p0_ui 的可变借用之前做完只读投影。
        let stranger_view = self.stranger_view_data(&item);
        let p0_ui = &mut self.p0_ui;
        let selection_empty = p0_ui.selection.is_empty();
        // 选择态下的行点击先收集、等 show 返回并释放对 selection 的只读借用后再落库，
        // 这样 MessageViewData 可以直接借 selection，无需每帧克隆整份已选集合（H11）。
        let mut selection_toggle = None;
        let mut selection_group_toggle: Option<Vec<i64>> = None;
        let mut hooks = |_ui: &mut Ui, slot: ui::pages::message_view::MessageViewHookSlot<'_>| {
            match slot {
                ui::pages::message_view::MessageViewHookSlot::RowContext(row) => {
                    if selection_empty {
                        // 右键预取真实权限（getMessageProperties），回包后菜单反映真实条目（V1）。
                        if let Some(cid) = selected_chat {
                            p0_prefetch_properties.push((cid, row.message_id));
                        }
                        // 右键这一下才组装权限快照（每帧对每条消息算一遍是浪费）。
                        let props = selected_chat
                            .and_then(|cid| menu_props_source.get(&(cid, row.message_id)).copied())
                            .unwrap_or_else(crate::store::permissions::MessageProps::default);
                        let (recent_emoji, reaction_expand) = Self::quick_reaction_bar(
                            selected_chat.and_then(|cid| menu_emoji_source.get(&cid)),
                            &menu_recent_emoji,
                            menu_reactions_allowed.as_deref(),
                            menu_mock,
                        );
                        let rights = crate::ui::pages::message::actions::MessageMenuRights {
                            props,
                            can_react: menu_can_react,
                            recent_emoji,
                            reaction_expand,
                            // 右键那一刻的正文选区：仅这一条消息里的选中片段会带过来。
                            selected_text:
                                crate::ui::pages::message::text_selection::selected_text_for(
                                    &ctx,
                                    row.message_id,
                                ),
                        };
                        p0_ui.message_menu.open(
                            &ctx,
                            row.message,
                            kind,
                            false,
                            selected_chat,
                            menu_copy_json,
                            rights,
                            // 右键菜单贴在指针当前位置打开；不能用整行中心。
                            row.pos,
                        );
                    } else {
                        selection_toggle = Some(row.message_id);
                    }
                }
                ui::pages::message_view::MessageViewHookSlot::SelectAlbum { ids } => {
                    selection_group_toggle = Some(ids);
                }
            }
        };
        let mut state = ui::pages::message_view::MessageViewUi {
            rows: &mut rows,
            jump: &mut jump,
            search: &mut search,
            draft: &mut draft,
            sidebar_open: &mut sidebar_open,
            music: self.music_player.as_mut(),
            ai_strip: &mut self.ai_strip,
            ai_input: &mut self.ai_input,
            sender_picker: &mut self.sender_picker,
        };
        // 连接异常时页头副标题换成状态文案 + 三点动画。
        let connection_status = self.connection.status_text();
        let data = ui::pages::message_view::MessageViewData {
            chat_id,
            account_id: &account_id,
            pane,
            title: &title,
            subtitle: &subtitle,
            connection: connection_status.as_deref(),
            accent,
            online: online_final,
            deleted: item.deleted,
            kind,
            avatar_radius,
            photo: item.photo.as_ref(),
            topic_avatar: topic_item.as_ref(),
            topic_button,
            topics: &topic_items,
            topics_loading: topic_loading,
            topics_loaded: topic_loaded,
            topic_active,
            topic_is_direct_messages: topic_mode.is_direct_messages,
            topic_placement: placement,
            topic_sidebar_layout,
            messages: &messages,
            selection: if selection_empty {
                None
            } else {
                Some(&p0_ui.selection)
            },
            opts,
            unread,
            highlight,
            measure_focus,
            target,
            target_unread: unread_jump.is_some(),
            initial_pending,
            initial_position_present: initial_position.is_some(),
            initial_position_offset: initial_position
                .filter(|position| target == Some(position.message_id))
                .map(|position| position.offset),
            show_skeleton,
            skeleton_fade_key,
            history_page_merged,
            preview_skeleton,
            force_bottom,
            stick_to_bottom,
            scroll_offset: Some(self.message_detail.scroll_offset),
            summary_hold,
            top_inset,
            tag_left,
            tag_top,
            tag_bottom,
            messages_loaded,
            has_more,
            pending,
            has_more_newer,
            unread_total,
            input_context: &input_context,
            show_ai_switch,
            ai_mode,
            ai_composer_height,
            ai_strip_height,
            ai_strip: ai_strip_data,
            ai_input: ai_input_data,
            membership: membership_bar.as_ref(),
            dm_blocked,
            secret_notice: secret_notice.as_deref(),
            pinned: Some(&pinned_data),
            pinned_count,
            music,
            translate,
            previous_top_card,
            stranger: stranger_view.as_ref(),
            chat_menu,
        };
        let out = ui::pages::message_view::show(ui, &mut state, &data, &mut hooks);
        // 行点击的勾选切换在 show 结束后落库：此时 selection 的只读借用与 hooks 都已释放。
        drop(hooks);
        drop(data);
        if let Some(ids) = selection_group_toggle {
            if !p0_ui.selection.toggle_group(&ids) {
                crate::ui::components::toast::warning(crate::i18n::tr_owned("LimitReached"));
            }
            ui.ctx().request_repaint();
        }
        if let Some(id) = selection_toggle {
            if !p0_ui.selection.toggle(id) {
                crate::ui::components::toast::warning(crate::i18n::tr_owned("LimitReached"));
            }
            ui.ctx().request_repaint();
        }
        // 结果面板展开时点了消息区空白处：只收起列表，搜索条与查询保留，
        // 再点搜索图标 / 输入框重新展开。
        // 页头（返回 / 标题 / 搜索 / 更多）不算空白：点搜索图标这一帧既要展开列表，
        // 不能再被这里立刻收起（从别的软件切回来时，按下与抬起会落在同一帧）。
        let header_bottom = pane.top() + out.header_band_height;
        let outside_press = ui.ctx().input(|input| input.pointer.primary_pressed())
            && ui
                .ctx()
                .input(|input| input.pointer.interact_pos())
                .is_some_and(|pos| {
                    pos.y > header_bottom
                        && pane.contains(pos)
                        && !search.overlay_rect.is_some_and(|panel| panel.contains(pos))
                });
        if search.open && !search.results_collapsed && outside_press {
            search.collapse_results();
        }
        // 右键预取的 TDLib 请求在借用结束后统一发出（V1：菜单权限来自 getMessageProperties）。
        for (cid, mid) in p0_prefetch_properties {
            self.prefetch_message_properties(cid, mid);
            self.prefetch_available_reactions(cid, mid);
        }
        // 画完立刻还回托盘数据（借用只在上面这一段有效）。
        self.chat_actions.composer_attachments.items = attachments;

        // 顶栏「更多」菜单被点的条目（面板在组件里画，动作由 App 统一分发）。
        for action in crate::ui::pages::message::header_menu::take_pending() {
            self.dispatch_chat_header_menu(ui, action);
        }
        // 菜单里的清空历史 / 退出 / 删除要二次确认（统一 modal，遮罩 black/40）。
        self.draw_chat_menu_confirm(ui.ctx());
        // 陌生人操作栏「屏蔽用户」的确认框（统一 modal）。
        self.draw_stranger_block_confirm(ui.ctx());
        // 礼物消息点击后的详情弹窗（复用资料页 gift::detail_dialog）。
        self.draw_message_gift_detail(ui.ctx());

        // 四块组件的动作：按绘制顺序分发给已有业务方法（不在组件里发请求）。
        let translating = translate.as_ref().is_some_and(|data| data.translating);
        let translate_menu_open = translate.as_ref().is_some_and(|data| data.menu_open);
        for event in out.music_events {
            self.handle_music_player_event(event);
        }
        for action in out.translate_actions {
            match action {
                crate::ui::components::chat_translate_bar::ChatTranslateEntryAction::Bar(
                    action,
                ) => match action {
                    crate::ui::components::chat_translate_bar::ChatTranslateAction::Toggle => {
                        self.chat_translate_set_on(chat_id, !translating)
                    }
                    crate::ui::components::chat_translate_bar::ChatTranslateAction::More => {
                        self.ai.chat_translate_menu_open = if translate_menu_open {
                            None
                        } else {
                            Some(chat_id)
                        };
                        ui.ctx().request_repaint();
                    }
                    crate::ui::components::chat_translate_bar::ChatTranslateAction::Hide => {
                        self.chat_translate_hide(chat_id)
                    }
                },
                crate::ui::components::chat_translate_bar::ChatTranslateEntryAction::Menu(
                    action,
                ) => {
                    match action {
                        crate::ui::components::chat_translate_bar::ChatTranslateMenuAction::SelectLanguage(
                            index,
                        ) => {
                            // 菜单下标 == 设置页下标（唯一目录：`translate::option_labels()`，
                            // 0 = 跟随语言包，1..=12 = 语言）。
                            self.settings.translate.target =
                                index.min(crate::translate::option_count() - 1);
                            self.ai.auto_gate_cache.clear();
                            self.ai_clear_auto_translations(chat_id);
                            self.ai.chat_translate_menu_open = None;
                            ui.ctx().request_repaint();
                        }
                        crate::ui::components::chat_translate_bar::ChatTranslateMenuAction::DoNotTranslate => {
                            self.chat_translate_exclude_detected(chat_id);
                        }
                        crate::ui::components::chat_translate_bar::ChatTranslateMenuAction::Hide => {
                            self.chat_translate_hide(chat_id)
                        }
                    }
                }
            }
        }
        for action in out.ai_strip_actions {
            match action {
                crate::ui::components::ai_activity_strip::AiStripAction::Approve => {
                    self.ai_settle_approval(true, "用户允许");
                }
                crate::ui::components::ai_activity_strip::AiStripAction::Reject => {
                    self.ai_settle_approval(false, "own.appdata.declined_by_user");
                }
                crate::ui::components::ai_activity_strip::AiStripAction::Copy(text) => {
                    ui.ctx().copy_text(text);
                    crate::ui::components::toast::success("own.common.copied");
                }
                crate::ui::components::ai_activity_strip::AiStripAction::ToggleExpanded => {}
            }
        }
        for request in out.ai_composer_requests {
            self.ai_composer_execute(request);
        }

        // 放回 UI 状态；绘制期间若通过音乐 / AI 动作切了会话，新会话的状态优先。
        let switched = self.selected_chat != Some(chat_id);
        self.message_detail.rows = rows;
        self.message_detail.search = search;
        self.draft = draft;
        if !switched {
            // 组件内部的跳转目标 / 高亮写回；hook 里 jump_to_message 设置的 target 优先。
            let hook_target = self.message_detail.jump_state.target;
            if hook_target.is_some() {
                jump.target = hook_target;
            }
            self.message_detail.jump_state = jump;
            self.topics.sidebar_open = sidebar_open;
            self.messages = messages;
        }

        if !switched {
            // 滚动业务（与搬迁前同一顺序；绘制已在组件里完成）。
            let scroll = out.scroll;
            let offset = scroll.offset;
            let max_scroll = scroll.max_scroll;
            let at_bottom = offset >= max_scroll - 24.0;
            self.message_detail.scroll_offset = offset;
            self.message_detail.max_scroll = max_scroll;
            self.message_detail.viewport_height = scroll.viewport_height;
            self.message_detail.at_bottom = scroll.at_bottom;
            if scroll.scroll_interrupted {
                // 缓动途中被滚轮 / 拖动 / 滚动条接管：立刻放开「一键到底」，
                // 否则下一帧又会把视口朝底部拉。
                self.message_detail.force_bottom = false;
                self.message_detail.force_bottom_at = None;
                self.message_detail.force_bottom_settle = 0;
                self.message_detail.bottom_content_height = 0.0;
            }
            // 跳转 / 置底的缓动还在跑：定位与收敛期间同样不补页、不报已读。
            let scroll_motion_active = self.message_detail.jump_state.scroll_motion.is_some();
            if scroll.target_rect.is_some() {
                self.message_detail.jump_target_since = None;
                if unread_jump.is_some() {
                    // The unread boundary is positioned inside the ScrollArea.
                    self.message_detail.at_bottom = false;
                    // 未读切片跳转的目标已经画到：下一帧起恢复正常滚动 / 已读判定。
                    // 首屏打开时仍由 initial_loading 收敛块负责清了 initial_pending 后再收尾。
                    if !initial_pending {
                        self.message_detail.pending_unread = false;
                    }
                }
                self.message_detail.force_bottom = false;
            }
            // 跳转等太久还没画到目标（消息被删除 / 补页失败）：放弃定位，避免每帧全量绘制。
            let waiting = self.message_detail.jump_state.target.is_some()
                || (self.message_detail.pending_unread && self.history.slice_jump.is_none());
            if !waiting {
                self.message_detail.jump_target_since = None;
            } else if self.message_detail.jump_target_since.is_none() {
                self.message_detail.jump_target_since = Some(self.clock);
            } else if self.clock - self.message_detail.jump_target_since.unwrap_or(self.clock) > 5.0
            {
                self.message_detail.jump_state.target = None;
                self.message_detail.pending_unread = false;
                self.message_detail.jump_target_since = None;
                self.requested_slices.clear();
                crate::ui::components::toast::warning("own.appdata.couldn_t_locate_the_message");
            }
            // 滚动到底按钮：贴在输入条上沿；点击后重置「一键到底」并清未读角标。
            // 有未加载的更新消息时不再沿路径逐页补，直接整窗换到最新一页 / 未读边界切片。
            if scroll.scroll_to_bottom_clicked {
                self.jump_to_bottom(scroll.visible_max_id);
            }
            let slice_jump_in_flight = self.history.slice_jump.is_some();
            // 定位帧里滚动偏移还是旧窗口的（目标行本帧才 scroll_to_rect 过去），
            // 这时 sentinel / near_top 的几何不可信，不能拿它去补历史。
            let positioning = scroll.target_rect.is_some()
                || force_bottom
                || self.message_detail.jump_state.target.is_some()
                || self.message_detail.pending_unread
                || scroll_motion_active;
            // 用户在中段正常上滚时，补页会在滚动途中换掉整段内容（配合行高从估计
            // 校正成实际），看起来就是列表在跳。顶部 sentinel 进视口这条精确信号
            // 保留；去重仍由 `request_older_messages` 的 pending / 冷却负责。
            let sentinel = scroll.request_older;
            let near_top = has_more
                && !self.messages.is_empty()
                && wants_older(offset, self.message_detail.viewport_height, false);
            if !initial_pending && !slice_jump_in_flight && !positioning && (sentinel || near_top) {
                let _ = self.request_older_messages();
            }
            // —— 滚动已读上报——
            // 只按「真正落在视口里、且在输入条上方」的消息上报：几何由 message_view
            // 按输入条上沿裁好（visible_min_id ..= visible_max_id），这里只负责时机——
            // 窗口真的在前台、没有在跳转 / 定位、视口稳定 200ms。
            //
            // 多画的行、full_frames 兜底时的整段历史）交给 viewMessages：消息还没
            // 滚到输入条上方就被标成已读。可见集合变化后才重新计时，发送后保留
            // `view_pending`，同一视口不会每 200ms 重报。
            if !initial_pending && !self.mock {
                if let Some(chat_id) = self.selected_chat {
                    let front = ui.ctx().input(|input| {
                        let viewport = input.viewport();
                        !viewport.minimized.unwrap_or(false) && viewport.focused != Some(false)
                    });
                    // 跳转 / 未读定位期间视口里的行只是「瞬间路过」，不算读到了。
                    let settling = self.message_detail.jump_state.target.is_some()
                        || self.message_detail.pending_unread
                        || self.history.slice_jump.is_some()
                        || scroll_motion_active;
                    if front && !settling {
                        // 上报全部可见消息：`viewMessages` 不仅推进收件箱边界，
                        // 还会清除每个传入消息的 `contains_unread_mention` /
                        // `unread_reactions`；只传最大值会漏掉同屏更早的未读提示。
                        if let (Some(min_id), Some(max_id)) =
                            (scroll.visible_min_id, scroll.visible_max_id)
                        {
                            let mut ids: Vec<i64> = self
                                .messages
                                .iter()
                                .filter(|message| message.id >= min_id && message.id <= max_id)
                                .map(|message| message.id)
                                .collect();
                            if !ids.contains(&max_id) {
                                ids.push(max_id);
                            }
                            ids.sort_unstable();
                            ids.dedup();
                            if !ids.is_empty() && self.message_detail.view_pending != ids {
                                self.message_detail.view_pending = ids;
                                self.message_detail.view_pending_at = Some(self.clock);
                            }
                        }
                        // 防抖：视口稳定 200 ms 才发（滚动途中不追着发请求）。
                        if let Some(pending_at) = self.message_detail.view_pending_at {
                            if self.clock - pending_at >= 0.2 {
                                // 发完保留当前集合：下一帧「候选 == 已报值」就不会再排一次，
                                // 不再周期性重报（切会话时 reset_message_detail 会清掉）。
                                self.message_detail.view_pending_at = None;
                                let ids = self.message_detail.view_pending.clone();
                                self.send(
                                    crate::tdlib::api::td_api::view_messages(chat_id, ids, false)
                                        .source(
                                            crate::tdlib::api::td_api::MessageSource::messageSourceChatHistory,
                                        )
                                        .with_extra(&format!("view_messages:{chat_id}")),
                                );
                            }
                        }
                    }
                }
            }
            // 滚到已加载窗口底部时只补一页；
            // 补回来的内容接在下面，视口不跟着被拽进新页，用户继续滚才继续补。
            let at_loaded_bottom = max_scroll - offset <= 24.0;
            let waiting_jump = self.history.slice_jump.is_some()
                || self.message_detail.jump_state.target.is_some()
                || self.message_detail.pending_unread
                || scroll_motion_active;
            if !initial_pending
                && !force_bottom
                && !waiting_jump
                && !positioning
                && has_more_newer
                && at_loaded_bottom
            {
                self.request_newer_messages();
            }
            // 「一键到底」要一直保持到真的贴底、并且内容总高连续两帧不再变化。
            if force_bottom && self.message_detail.force_bottom {
                let content_height = scroll.content_height;
                let height_stable =
                    (self.message_detail.bottom_content_height - content_height).abs() <= 0.5;
                self.message_detail.bottom_content_height = content_height;
                let reached = (max_scroll - offset).abs() <= 0.5;
                if reached && height_stable {
                    self.message_detail.force_bottom_settle =
                        self.message_detail.force_bottom_settle.saturating_add(1);
                } else {
                    self.message_detail.force_bottom_settle = 0;
                }
                let started = *self
                    .message_detail
                    .force_bottom_at
                    .get_or_insert(self.clock);
                let timed_out = self.clock - started > 3.0;
                // 多等一帧：贴底后补新页 / 顶部 sentinel 变高还会再改一次内容高度。
                if self.message_detail.force_bottom_settle >= 2 || timed_out {
                    self.message_detail.force_bottom = false;
                    self.message_detail.force_bottom_at = None;
                    self.message_detail.force_bottom_settle = 0;
                    self.message_detail.bottom_content_height = 0.0;
                    self.message_detail.at_bottom = if reached {
                        true
                    } else {
                        at_bottom
                            && !has_more_newer
                            && !(initial_pending && initial_position.is_some())
                    };
                }
            } else if !self.message_detail.force_bottom {
                self.message_detail.force_bottom_at = None;
                self.message_detail.force_bottom_settle = 0;
                self.message_detail.bottom_content_height = 0.0;
            }
            if initial_loading {
                // 揭示条件只看「这一帧能不能看到目标」：空会话看首屏回包是否落定；
                // 有阅读位置 / 未读边界时看定位目标是否已经画出；本来就跟底时直接算
                // 就绪。不再等整条 auto-fill 补页链结束，也不等 content_height 稳定
                // ——后台补页可以继续跑，消息不再被骨架屏挡住。
                let at_scroll_end = offset >= max_scroll - 0.5;
                let target_ready = if self.messages.is_empty() {
                    messages_loaded
                } else if initial_position.is_some() || unread_jump.is_some() {
                    scroll.target_rect.is_some()
                } else {
                    // 跟底打开：等真的贴到底再揭示，否则用户会先看到一帧半截列表，
                    // 下一帧再被 stick_to_bottom 拉下去。
                    at_scroll_end
                };
                self.message_detail.initial_layouts = if target_ready {
                    self.message_detail.initial_layouts.saturating_add(1)
                } else {
                    0
                };
                // 兜底：目标迟迟画不出来（补页失败 / 目标被删）也要揭示，
                // 不能把消息流永远留在骨架屏后面。
                let stalled = self.clock - self.message_detail.initial_started > 2.0;
                if self.message_detail.initial_layouts >= super::INITIAL_REVEAL_FRAMES || stalled {
                    let had_position = initial_position.is_some();
                    self.message_detail.initial_pending = false;
                    self.message_detail.initial_position = None;
                    self.message_detail.pending_unread = false;
                    self.message_detail.rows.clear_anchor_stuck();
                    if had_position {
                        self.history.has_more_newer = true;
                    }
                }
                ui.ctx()
                    .request_repaint_after(crate::pacing::frame_interval(ui.ctx()));
            } else if let Some((message_id, position_offset)) = scroll.visible_anchor {
                // 持久化的 bottom 只认真正停在末尾：force_bottom 只是置底动画 / 等待
                // 切片中的临时标志，或窗口后面还有未加载的新页（has_more_newer），
                // 把中间锚点存成 bottom:true 下次会直接丢锚点跳到最新。
                let bottom = self.message_detail.at_bottom
                    && !self.message_detail.force_bottom
                    && !has_more_newer
                    && self.message_detail.max_scroll - self.message_detail.scroll_offset <= 24.0;
                self.message_detail.reading_position =
                    Some(super::reading_position::SavedReadingPosition {
                        message_id,
                        offset: position_offset,
                        bottom,
                        read_inbox_max_id: self
                            .chats
                            .last_read_inbox_message_id(chat_id)
                            .unwrap_or(0),
                    });
            }
            // 真机性能探针（TD_PERF_LOG）：每秒输出帧耗时 / 窗口长度 / 滚动偏移。
            crate::app::perf_probe::frame(ui.ctx(), self.messages.len(), offset);
            // 顶部浮层（页头 + 顶部话题栏 + 置顶卡）高度，下一帧消息内容按它留白。
            if out.top_card_measured {
                self.message_detail.top_card_rect = out.top_card_rect;
                self.message_detail.top_inset = out.top_inset;
            }
        }

        // 动作分发：全部调用已有 App 方法，不在这里新写业务。
        let mut back = false;
        let mut open_profile = false;
        for action in out.actions {
            match action {
                ui::pages::message_view::MessageViewAction::Back => back = true,
                ui::pages::message_view::MessageViewAction::OpenProfile => open_profile = true,
                ui::pages::message_view::MessageViewAction::SelectTopic(Some(id)) => {
                    let topic = crate::store::topics::TopicRef { chat_id, id };
                    self.request_open_topic(topic);
                }
                ui::pages::message_view::MessageViewAction::SelectTopic(None) => {
                    self.request_close_topic();
                }
                ui::pages::message_view::MessageViewAction::LoadMoreTopics => {
                    self.load_more_topics(chat_id)
                }
                ui::pages::message_view::MessageViewAction::CycleTopicPlacement => {
                    // 轮换顺序在 App 的 TopicTagPosition 里维护（左侧 -> 底部 -> 顶部）。
                    let next = self.topics.tag_position.next();
                    self.topics.tag_position = next;
                    self.settings.appearance_extra.topic_tag_position = next.as_u8();
                }
                ui::pages::message_view::MessageViewAction::Search(action) => match action {
                    ui::pages::message::search::SearchAction::QueryChanged => {
                        self.message_detail.search_due_at = Some(self.clock + 0.3)
                    }
                    ui::pages::message::search::SearchAction::Submit => {
                        let query = self.message_detail.search.query.clone();
                        self.search_messages(&query, Some(chat_id));
                        self.message_detail
                            .search
                            .set_generation(self.chat_actions.search.generation);
                    }
                    ui::pages::message::search::SearchAction::Previous
                    | ui::pages::message::search::SearchAction::Next => {
                        if let Some(id) = self
                            .message_detail
                            .search
                            .selected_hit()
                            .map(|hit| hit.message_id)
                        {
                            self.jump_to_message(id);
                        }
                    }
                    ui::pages::message::search::SearchAction::Close => {
                        self.close_message_search();
                    }
                    ui::pages::message::search::SearchAction::Select(id) => {
                        self.jump_to_message(id)
                    }
                    ui::pages::message::search::SearchAction::CriteriaChanged => {
                        self.apply_search_criteria(chat_id);
                    }
                    ui::pages::message::search::SearchAction::JumpToDate => {
                        self.open_search_jump_date(chat_id);
                    }
                    ui::pages::message::search::SearchAction::None => {}
                },
                ui::pages::message_view::MessageViewAction::Pinned(action) => match action {
                    ui::pages::message::pinned::PinnedAction::Cycle => self.pinned_cycle(),
                    ui::pages::message::pinned::PinnedAction::OpenList => {
                        self.request_page_transition(
                            crate::ui::layout::page_transition::Direction::Forward,
                            |app| app.pinned_open_page(),
                        );
                    }
                    ui::pages::message::pinned::PinnedAction::Dismiss => self.pinned_dismiss(),
                    ui::pages::message::pinned::PinnedAction::Select(id) => self.pinned_select(id),
                    ui::pages::message::pinned::PinnedAction::InlineButton => {
                        if let (Some(message_id), Some(button)) =
                            (pinned_current_id, pinned_button.clone())
                        {
                            self.handle_message_ui_event(
                                crate::ui::pages::message::MessageUiEvent::InlineKeyboard {
                                    message_id,
                                    button,
                                },
                                ui.ctx(),
                            );
                        }
                    }
                    ui::pages::message::pinned::PinnedAction::None => {}
                },
                ui::pages::message_view::MessageViewAction::Stranger(action) => {
                    self.handle_stranger_action(chat_id, action, ui.ctx());
                }
                ui::pages::message_view::MessageViewAction::Selection(action) => {
                    self.handle_message_action(ui.ctx(), action);
                }
            }
        }
        if back {
            // 话题详情：第一次返回先回会话的「全部消息」，再返回才离开会话。
            if self.topics.current.is_some() {
                self.request_close_topic();
            } else {
                self.request_page_transition(
                    crate::ui::layout::page_transition::Direction::Back,
                    |app| {
                        app.save_reading_position();
                        app.draft_leave_chat();
                        app.set_selected_chat(None);
                        app.messages.clear();
                    },
                );
            }
            return;
        }
        if open_profile {
            self.open_profile(profile_data_for_action);
            return;
        }
        if out.early_exit {
            return;
        }

        // 成员底栏动作（加入 / 静音 / 私信）。
        if let Some(action) = out.membership {
            self.handle_membership_action(chat_id, action);
        }
        let input = out.input;
        if let Some(action) = input.sender_action {
            self.dispatch_sender_picker(action);
        }
        if let Some(snapshot) = input.restore_entities {
            if snapshot.draft == self.draft {
                self.restore_composer_entities(&snapshot.emoji_spans, snapshot.formats);
                ui.ctx().request_repaint();
            } else if input.draft_changed {
                self.reconcile_composer_edits(&previous_draft, &input.text_edits);
                ui.ctx().request_repaint();
            }
        } else if input.draft_changed {
            self.reconcile_composer_edits(&previous_draft, &input.text_edits);
            // 本帧的 TextEdit 已按旧 span 绘制；实体重放完成后立即重排下一帧，
            // 避免删除第一个相同 fallback 的 custom emoji 时短暂继续显示旧 ID。
            ui.ctx().request_repaint();
        }
        if let Some(action) = input.format_action {
            if action.kind == Some(crate::store::draft_format::FormatKind::Date) {
                // 日期需要先选时间点：记下选区，等弹窗确认后再落实体（V3：有可见反馈）。
                self.date_picker_range = Some(action.range.clone());
                self.open_date_picker();
            } else {
                // 空选区（只按了快捷键）不算成功：格式没有作用对象，必须给可见反馈（V3）。
                let applied = match action.kind {
                    Some(kind) => {
                        self.draft_formats
                            .toggle(&self.draft, action.range.clone(), kind)
                    }
                    None => self
                        .draft_formats
                        .clear_range(&self.draft, action.range.clone()),
                };
                if !applied {
                    crate::ui::components::toast::info(crate::i18n::tr_owned(
                        "own.appdata.select_the_text_to_format_first",
                    ));
                }
            }
        }
        if input.cancel_mode {
            if self.chat_actions.composer.editing.is_some() {
                // 取消编辑：恢复进入编辑前的草稿，不能把原消息正文留在输入框里发出去。
                self.composer_cancel_edit();
            } else {
                self.chat_actions.composer.reply_to = None;
                self.chat_actions.composer.reply_quote = None;
                self.chat_actions.composer.reply_poll_option = None;
                if self.chat_actions.composer_attachments.items.is_empty() {
                    self.draft.clear();
                    self.clear_draft_entities();
                }
            }
        }
        // 附件删除只走下面的 `attachment_actions`：input.rs 的 `remove_attachment` 是同一动作的
        // 兼容投影（由 tray 的 Remove 派生），两边都处理会把下一个附件也删掉。
        if input.edit_last_requested {
            if let Some(id) = self
                .messages
                .iter()
                .rev()
                .find(|message| message.outgoing)
                .map(|message| message.id)
            {
                self.composer_start_edit(id);
            }
        }
        if input.paste_images > 0 || !input.dropped_files.is_empty() {
            // 什么都不会发生。这里从本帧输入事件里取 PasteImage 的像素，编码成 PNG 落到
            // 数据目录的临时目录，再走和拖入文件同一个入口（附件托盘可见 = 结果反馈）。
            let mut paths: Vec<std::path::PathBuf> = Vec::new();
            if input.paste_images > 0 {
                let images: Vec<std::sync::Arc<egui::ColorImage>> = ui.input(|i| {
                    i.events
                        .iter()
                        .filter_map(|event| match event {
                            egui::Event::PasteImage(image) => Some(std::sync::Arc::clone(image)),
                            _ => None,
                        })
                        .collect()
                });
                if images.is_empty() {
                    // 后端没给像素（只有计数）时的兜底：明确告知，不要静默。
                    eprintln!("[attach] 粘贴图片：本帧没有 PasteImage 像素，按不支持处理");
                    crate::ui::components::toast::info(
                        "当前环境不支持直接粘贴图片，请拖入文件或从附件菜单选择",
                    );
                } else {
                    let dir = self.data_dir.join("paste");
                    static PASTE_SEQ: std::sync::atomic::AtomicU64 =
                        std::sync::atomic::AtomicU64::new(0);
                    for image in &images {
                        let seq = PASTE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                        let path = dir.join(format!("paste-{}-{seq}.png", std::process::id()));
                        let encoded = (|| -> Result<(), String> {
                            std::fs::create_dir_all(&dir)
                                .map_err(|e| format!("创建临时目录失败：{e}"))?;
                            let mut rgba = Vec::with_capacity(image.pixels().len() * 4);
                            for pixel in image.pixels() {
                                rgba.extend_from_slice(&pixel.to_srgba_unmultiplied());
                            }
                            let [width, height] = image.resolution();
                            let buffer =
                                image::RgbaImage::from_raw(width as u32, height as u32, rgba)
                                    .ok_or_else(|| {
                                        "own.appdata.the_pasted_image_size_doesn_t_match"
                                            .to_string()
                                    })?;
                            buffer
                                .save_with_format(&path, image::ImageFormat::Png)
                                .map_err(|e| format!("编码 PNG 失败：{e}"))
                        })();
                        match encoded {
                            Ok(()) => paths.push(path),
                            Err(error) => {
                                eprintln!("[attach] 粘贴图片保存失败：{error}");
                                crate::ui::components::toast::error(format!(
                                    "粘贴图片失败：{error}"
                                ));
                            }
                        }
                    }
                }
            }
            paths.extend(input.dropped_files);
            self.composer_add_files(paths, false);
        }
        if input.send {
            self.send_draft();
        }
        if let Some(anchor) = input.emoji_anchor {
            // 表情钮是开关：面板开着（或刚被本帧的外部点击关掉）→ 收起面板；
            // 移动端同时把焦点还给输入框把键盘弹起来（图3 的键盘图标语义），
            // 桌面只收起。反之打开面板时主动放弃输入框焦点，Android 键盘随之收起。
            let was_closed_outside = std::mem::take(&mut self.emoji_picker_closed_this_frame);
            let picker_open = matches!(
                self.emoji_picker.as_ref().map(|picker| picker.host),
                Some(ui::overlays::emoji_picker::Host::Composer)
            ) || was_closed_outside;
            if picker_open {
                self.emoji_picker = None;
                if self.mobile_picker_layout(ui.ctx()) {
                    ui::pages::message::input::request_composer_focus(ui.ctx());
                }
            } else {
                self.open_composer_emoji(anchor);
                ui.ctx().memory_mut(|memory| memory.stop_text_input());
            }
        } else {
            self.emoji_picker_closed_this_frame = false;
        }
        if input.ai_clicked {
            // 普通输入条的 AI 切换钮：切到 AI 输入框（草稿迁移 + 聚焦由 activate 完成）。
            self.ai_composer_activate();
        }
        if input.attach_clicked {
            // 曲别针只翻转菜单展开态：真正的动作由菜单回传（AttachMenuAction → composer_attach_action）。
            self.chat_actions.composer.attach_menu_open ^= true;
        }
        if input.attach_menu_close {
            self.chat_actions.composer.attach_menu_open = false;
        }
        if let Some(action) = input.attach_menu_action {
            self.composer_attach_action(action);
        }
        for action in input.attachment_actions {
            self.composer_handle_tray_action(action);
        }
        if let Some(mention) = input.mention.clone() {
            let mut selected_mention = None;
            let q = mention.query.to_lowercase();
            // 全部匹配的联系人交给选择器：超过三行时在弹层内上下滚动。
            let contacts = self
                .contacts
                .iter()
                .filter(|contact| {
                    q.is_empty()
                        || contact.name.to_lowercase().contains(&q)
                        || contact
                            .username
                            .as_deref()
                            .is_some_and(|username| username.to_lowercase().contains(&q))
                })
                .collect::<Vec<_>>();
            if let Some(base) = out.composer_anchor {
                if let Some(handle) = ui::pages::message_view::mention_picker(
                    ui,
                    base,
                    out.pane_width,
                    &mention.query,
                    &contacts,
                ) {
                    selected_mention = Some(handle);
                }
            }
            if let Some(handle) = selected_mention {
                let replacement = format!("@{handle}");
                if let Some((range, insertion)) = ui::pages::message::input::mention_replacement(
                    &self.draft,
                    &mention,
                    &replacement,
                ) {
                    let inserted = self.composer_replace_range(range, &insertion, None);
                    let cursor = inserted.end;
                    ui::pages::message::input::set_composer_cursor(
                        ui.ctx(),
                        &self.draft,
                        cursor..cursor,
                        true,
                    );
                }
            }
        }
        if let Some(command) = input.command.clone() {
            let query = command.query.to_lowercase();
            // 只按命令名前缀匹配（大小写不敏感），保持 Bot 返回的顺序。
            let commands = self
                .composer_command_suggestions(&item)
                .into_iter()
                .filter(|suggestion| {
                    query.is_empty() || suggestion.command.to_lowercase().starts_with(&query)
                })
                .collect::<Vec<_>>();
            let mut selected_command = None;
            if let Some(base) = out.composer_anchor {
                selected_command = ui::pages::message_view::command_picker(
                    ui,
                    base,
                    out.pane_width,
                    &command.query,
                    &commands,
                );
            }
            if let Some(command_name) = selected_command {
                let replacement = format!("/{command_name}");
                if let Some((range, insertion)) = ui::pages::message::input::command_replacement(
                    &self.draft,
                    &command,
                    &replacement,
                ) {
                    let inserted = self.composer_replace_range(range, &insertion, None);
                    let cursor = inserted.end;
                    ui::pages::message::input::set_composer_cursor(
                        ui.ctx(),
                        &self.draft,
                        cursor..cursor,
                        true,
                    );
                }
            }
        }
    }

    /// 当前会话可用的 Bot 命令：私聊 bot（userFullInfo.bot_info.commands）、
    /// 普通群 / 超级群的 bot_commands 三种来源合成一份候选快照。
    fn composer_command_suggestions(
        &self,
        item: &crate::store::models::ChatItem,
    ) -> Vec<ui::pages::message_view::CommandSuggestion> {
        let mut out = Vec::new();
        let mut push = |bot_user_id: i64, command: &crate::store::bot_commands::BotCommandItem| {
            let bot = self.users.get(&bot_user_id);
            out.push(ui::pages::message_view::CommandSuggestion {
                bot_name: bot
                    .map(|bot| bot.display())
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| "Bot".to_owned()),
                bot_accent: bot.map(|bot| bot.accent).unwrap_or(0),
                // 跨帧快照需要拥有头像数据（H11：随建议跨过对 self 的不可变借用）。
                bot_photo: bot.and_then(|bot| bot.photo.clone()),
                bot_deleted: bot.is_some_and(|bot| bot.deleted),
                command: command.command.clone(),
                description: command.description.clone(),
                is_ephemeral: command.is_ephemeral,
            });
        };
        if item.kind == crate::store::models::ChatKind::Bot {
            if let Some(user_id) = item.user_id {
                for command in self.bot_commands.user_commands(user_id) {
                    push(user_id, command);
                }
            }
        }
        if let Some(group_id) = item.basic_group_id {
            for bot in self.bot_commands.basic_group_commands(group_id) {
                for command in &bot.commands {
                    push(bot.bot_user_id, command);
                }
            }
        }
        if let Some(supergroup_id) = item.supergroup_id {
            for bot in self.bot_commands.supergroup_commands(supergroup_id) {
                for command in &bot.commands {
                    push(bot.bot_user_id, command);
                }
            }
        }
        out
    }

    /// 陌生人操作栏 / 账号信息卡的只读投影。
    ///
    /// 显示依据是 TDLib 的 `chat.action_bar`（单一判定，见 V1），不用 `!is_contact` 近似；
    /// 账号信息卡的「非官方账号」读 `userFullInfo.bot_verification`（不是蓝 V）。
    fn stranger_view_data(
        &self,
        item: &crate::store::models::ChatItem,
    ) -> Option<ui::pages::message::stranger::StrangerViewData> {
        use ui::pages::message::stranger::{
            account_for, actions_for, StrangerAccountData, StrangerViewData,
        };
        let user = item.user_id.and_then(|id| self.users.get(&id));
        let actions = actions_for(&item.action_bar, user, item.user_id.is_some(), item.blocked);
        let account = account_for(&item.action_bar, user).map(|info| {
            let (country_flag, country_name) = self.stranger_country(&info.phone_country_code);
            let title = user
                .map(|user| user.display())
                .filter(|title| !title.trim().is_empty())
                .unwrap_or_else(|| item.title.clone());
            let verification_text = user
                .and_then(|user| user.bot_verification.as_ref())
                .and_then(|verification| {
                    if !verification.custom_description.is_empty() {
                        return Some(verification.custom_description.clone());
                    }
                    let bot_name = self
                        .users
                        .get(&verification.bot_user_id)
                        .map(|bot| bot.first_name.trim())
                        .filter(|name| !name.is_empty())?;
                    Some(
                        crate::i18n::tr_owned("BotVerifierRepresentatives")
                            .replace("{0}", bot_name),
                    )
                })
                .filter(|text| !text.trim().is_empty());
            let now = crate::store::models::unix_now();
            let mut notices = Vec::new();
            if info.last_photo_change_date != 0 {
                let relative = ui::pages::message::stranger::relative_time_text(
                    info.last_photo_change_date,
                    now,
                );
                notices.push(crate::i18n::tr_key_fmt(
                    "ContactInfoUserUpdatedPhoto",
                    &[("0", &relative)],
                ));
            }
            if info.last_name_change_date != 0 {
                let relative = ui::pages::message::stranger::relative_time_text(
                    info.last_name_change_date,
                    now,
                );
                notices.push(crate::i18n::tr_key_fmt(
                    "ContactInfoUserUpdatedName",
                    &[("0", &relative)],
                ));
            }
            StrangerAccountData {
                title,
                is_contact: user.is_some_and(|user| user.is_contact),
                country_flag,
                country_name,
                registration_year: if info.shows_registration() {
                    info.registration_year
                } else {
                    0
                },
                registration_month: if info.shows_registration() {
                    info.registration_month
                } else {
                    0
                },
                verification_text,
                notices,
                common_groups: user.map(|user| user.group_in_common_count).unwrap_or(0),
            }
        });
        (actions.is_some() || account.is_some()).then_some(StrangerViewData { actions, account })
    }

    /// 账号信息卡的电话国家行：`AccountInfo.phone_number_country_code` → 国旗 + 本地化国家名。
    ///
    /// 陌生人的 `user.phone_number` 通常为空，不能拿它反推国家；国家表优先用 TDLib
    /// `getCountries` 的本地名，英文界面取英文名（fallback 表的中文名不能漏进英文）。
    fn stranger_country(&self, code: &str) -> (String, String) {
        let code = code.trim().to_ascii_uppercase();
        if code.is_empty() {
            return (String::new(), String::new());
        }
        let prefer_chinese = crate::i18n::tr("formatterMonthYear", "MMMM yyyy").contains('年');
        let Some(country) = self
            .auth
            .countries
            .iter()
            .find(|country| country.code.eq_ignore_ascii_case(&code))
        else {
            return (iso_flag(&code), code);
        };
        let flag = if country.flag.trim().is_empty() {
            iso_flag(&code)
        } else {
            country.flag.trim().to_owned()
        };
        let name = if prefer_chinese {
            if country.name.trim().is_empty() {
                country.english_name.clone()
            } else {
                // 演示/离线兜底国家表的 name 是 own.message.* 键，必须翻译后再显示。
                crate::i18n::tr_owned(&country.name)
            }
        } else if !country.english_name.trim().is_empty() {
            country.english_name.clone()
        } else {
            country.name.clone()
        };
        (flag, name)
    }

    /// 陌生人操作栏动作分发（第二层权限校验：动作端再判一次，见 V1）。
    fn handle_stranger_action(
        &mut self,
        chat_id: i64,
        action: ui::pages::message::stranger::StrangerAction,
        ctx: &egui::Context,
    ) {
        use ui::pages::message::stranger::StrangerAction;
        match action {
            StrangerAction::AddContact => self.stranger_add_contact(chat_id, ctx),
            StrangerAction::Block => self.stranger_request_block(chat_id, ctx),
            StrangerAction::Unarchive => self.stranger_unarchive(chat_id, ctx),
            StrangerAction::Dismiss => self.stranger_dismiss_action_bar(chat_id, ctx),
        }
    }

    /// 「取消归档」：`chatActionBarReportAddBlock.can_unarchive` 为真时出现；
    /// 解除归档 = `addChatToList(chatListMain)` +
    /// 通知设置恢复默认（通知设置由 TDLib 按文档同时恢复，本端只发列表请求）。
    fn stranger_unarchive(&mut self, chat_id: i64, ctx: &egui::Context) {
        use crate::tdlib::api::td_api as td;
        let Some(item) = self.chat_by_id(chat_id) else {
            return;
        };
        let allowed = matches!(
            item.action_bar,
            crate::store::models::ChatActionBarInfo::ReportAddBlock {
                can_unarchive: true,
                ..
            }
        );
        if !allowed {
            crate::ui::components::toast::warning(crate::i18n::tr_owned(
                "own.appdata.this_action_is_currently_unavailable",
            ));
            return;
        }
        if self.mock {
            self.chats
                .set_action_bar(chat_id, crate::store::models::ChatActionBarInfo::AddContact);
            crate::ui::components::toast::success(crate::i18n::tr_owned("own.appdata.unarchived"));
            ctx.request_repaint();
            return;
        }
        let _ = self.queue.push(
            format!("p0_stranger_unarchive:{chat_id}"),
            Priority::High,
            td::add_chat_to_list(chat_id, td::ChatList::chatListMain),
        );
        ctx.request_repaint();
    }

    /// 「添加联系人」：发 `addContact`（p0_ 回包才给成功提示，不再先 toast 后失败）。
    fn stranger_add_contact(&mut self, chat_id: i64, ctx: &egui::Context) {
        use crate::tdlib::api::td_api as td;
        let Some(item) = self.chat_by_id(chat_id).cloned() else {
            return;
        };
        let Some(user_id) = item.user_id else {
            return;
        };
        if !item.action_bar.is_report_add_block()
            && !matches!(
                item.action_bar,
                crate::store::models::ChatActionBarInfo::AddContact
            )
        {
            crate::ui::components::toast::warning(crate::i18n::tr_owned(
                "own.appdata.this_action_is_currently_unavailable",
            ));
            return;
        }
        if self.mock {
            crate::ui::components::toast::info("示例数据构建不支持添加联系人");
            return;
        }
        let phone = self
            .users
            .get(&user_id)
            .and_then(|user| user.phone.clone())
            .unwrap_or_default();
        let (first, last) = self
            .users
            .get(&user_id)
            .filter(|user| !user.first_name.trim().is_empty() || !user.last_name.trim().is_empty())
            .map(|user| {
                (
                    user.first_name.trim().to_owned(),
                    user.last_name.trim().to_owned(),
                )
            })
            .unwrap_or_else(|| split_contact_name_for_menu(&item.title));
        let contact = td::ImportedContact::importedContact {
            phone_number: phone,
            first_name: first,
            last_name: last,
            note: None,
        };
        let _ = self.queue.push(
            format!("p0_stranger_add_contact:{chat_id}:{user_id}"),
            Priority::High,
            td::add_contact(user_id, contact, false),
        );
        ctx.request_repaint();
    }

    /// 「屏蔽用户」：先弹统一确认框（`BlockUserTitle` / `BlockUserAlert`），确认后才发请求。
    fn stranger_request_block(&mut self, chat_id: i64, ctx: &egui::Context) {
        let Some(item) = self.chat_by_id(chat_id).cloned() else {
            return;
        };
        let Some(user_id) = item.user_id else {
            return;
        };
        let allowed = item.action_bar.is_report_add_block()
            && !item.blocked
            && self
                .users
                .get(&user_id)
                .is_none_or(|user| !user.is_bot && !user.deleted);
        if !allowed {
            crate::ui::components::toast::warning(crate::i18n::tr_owned(
                "own.appdata.this_action_is_currently_unavailable",
            ));
            return;
        }
        ctx.data_mut(|data| {
            data.insert_temp(
                stranger_block_confirm_id(),
                StrangerBlockConfirm {
                    chat_id,
                    user_id,
                    // 屏蔽弹窗默认勾选「删除此次聊天」：确认后会话移出列表并关闭。
                    delete_chat: true,
                },
            );
        });
        ctx.request_repaint();
    }

    fn stranger_block_confirmed(&mut self, chat_id: i64, user_id: i64, delete_chat: bool) {
        use crate::tdlib::api::td_api as td;
        if self.mock {
            self.chats.set_blocked(chat_id, true);
            self.chats
                .set_action_bar(chat_id, crate::store::models::ChatActionBarInfo::None);
            crate::ui::components::toast::success(crate::i18n::tr_owned(
                "own.appdata.user_blocked",
            ));
            if delete_chat {
                self.request_close_chat_after_removed(chat_id);
            }
            return;
        }
        let request =
            td::set_message_sender_block_list(td::MessageSender::messageSenderUser { user_id })
                .block_list(td::BlockList::blockListMain);
        // 第四段是「删除会话」标记：回包成功后接着发 deleteChatHistory，保持官方顺序（先拉黑再删）。
        let queued = self.queue.push(
            format!(
                "p0_stranger_block:{chat_id}:{user_id}:{}",
                u8::from(delete_chat)
            ),
            Priority::High,
            request,
        );
        if !queued {
            crate::ui::components::toast::warning(crate::i18n::tr_owned(
                "own.appdata.the_request_queue_is_busy_please_try_again_later",
            ));
        }
    }

    /// 关闭 X：只发 `removeChatActionBar`，不屏蔽也不举报。
    fn stranger_dismiss_action_bar(&mut self, chat_id: i64, ctx: &egui::Context) {
        let Some(item) = self.chat_by_id(chat_id) else {
            return;
        };
        if matches!(
            item.action_bar,
            crate::store::models::ChatActionBarInfo::None
        ) {
            return;
        }
        if self.mock {
            self.chats
                .set_action_bar(chat_id, crate::store::models::ChatActionBarInfo::None);
            ctx.request_repaint();
            return;
        }
        let _ = self.queue.push(
            format!("p0_stranger_dismiss:{chat_id}"),
            Priority::High,
            crate::tdlib::api::td_api::remove_chat_action_bar(chat_id),
        );
        ctx.request_repaint();
    }

    /// `messageGift` 礼物详情：点击头行 / 卡片后由 `open_message_gift` 写入临时状态，
    /// 这里按帧读取并画资料页同一套 `detail_dialog`；关闭即移除。
    fn draw_message_gift_detail(&mut self, ctx: &egui::Context) {
        let id = egui::Id::unique("tdeeeg-message-gift-detail");
        let Some(gift) = ctx
            .data(|data| data.get_temp::<Option<profile_store::GiftTile>>(id))
            .flatten()
        else {
            return;
        };
        if ui::components::gift::detail_dialog(ctx, &gift) {
            ctx.data_mut(|data| {
                data.remove_temp::<Option<profile_store::GiftTile>>(id);
            });
            ctx.request_repaint();
        }
    }

    fn draw_stranger_block_confirm(&mut self, ctx: &egui::Context) {
        // 「屏蔽用户」确认框：统一 `settings_kit::modal_dialog`。
        use crate::ui::components::settings_kit;
        let Some(mut confirm) =
            ctx.data(|data| data.get_temp::<StrangerBlockConfirm>(stranger_block_confirm_id()))
        else {
            return;
        };
        let title = self
            .chats
            .get(confirm.chat_id)
            .map(|item| item.title.clone())
            .unwrap_or_default();
        let dialog_title = crate::i18n::tr_key_fmt("BlockUserTitle", &[("0", &title)]);
        let dialog_body = crate::i18n::tr_key_fmt("BlockUserAlert", &[("0", &title)]);
        // 「删除此次聊天」默认勾选：勾上才在拉黑后删会话并关对话。
        let delete_label = crate::i18n::tr("DeleteThisChat", "Delete this chat");
        let mut delete_chat = confirm.delete_chat;
        let outcome = settings_kit::modal_dialog(
            ctx,
            "stranger-block-confirm",
            &dialog_title,
            420.0,
            |ui: &mut egui::Ui| {
                ui.label(
                    egui::RichText::new(dialog_body)
                        .size(13.0)
                        .color(crate::theme::text_muted()),
                );
                ui.add_space(12.0);
                let _ = settings_kit::checkbox_row(ui, &delete_label, &mut delete_chat);
            },
            Some(|ui: &mut egui::Ui| -> settings_kit::ModalChoice {
                let mut choice = settings_kit::ModalChoice::None;
                if settings_kit::small_button(ui, &crate::i18n::tr_owned("Cancel"), false) {
                    choice = settings_kit::ModalChoice::Close;
                }
                if settings_kit::small_button(ui, &crate::i18n::tr_owned("BlockContact"), true) {
                    choice = settings_kit::ModalChoice::Primary;
                }
                choice
            }),
        );
        confirm.delete_chat = delete_chat;
        if outcome.closed {
            ctx.data_mut(|data| {
                data.remove_temp::<StrangerBlockConfirm>(stranger_block_confirm_id())
            });
            return;
        }
        if outcome.primary {
            ctx.data_mut(|data| {
                data.remove_temp::<StrangerBlockConfirm>(stranger_block_confirm_id())
            });
            self.stranger_block_confirmed(confirm.chat_id, confirm.user_id, delete_chat);
            return;
        }
        // 弹窗每帧重建：勾选状态写回临时数据，否则点了下一帧就弹回去。
        ctx.data_mut(|data| {
            data.insert_temp(stranger_block_confirm_id(), confirm);
        });
    }

    /// p0_ 回包：添加联系人 / 屏蔽 / 关闭操作栏。
    pub(super) fn on_stranger_action_response(&mut self, kind: &str, extra: &str) {
        if kind != "ok" {
            // 失败由 updates.rs 的 p0_ 通用错误分支 toast；本地不清操作栏，用户可重试。
            return;
        }
        let mut parts = extra.split(':');
        let tag = parts.next().unwrap_or_default();
        let chat_id = parts.next().and_then(|value| value.parse::<i64>().ok());
        let user_id = parts.next().and_then(|value| value.parse::<i64>().ok());
        let delete_chat = parts.next().is_some_and(|value| value == "1");
        match tag {
            "p0_stranger_add_contact" => {
                let (Some(chat_id), Some(user_id)) = (chat_id, user_id) else {
                    return;
                };
                if let Some(user) = self.users.get_mut(&user_id) {
                    user.is_contact = true;
                }
                if let Some(user) = self.users.get(&user_id) {
                    self.chats.apply_user(user);
                }
                self.chats
                    .set_action_bar(chat_id, crate::store::models::ChatActionBarInfo::None);
                crate::ui::components::toast::success(crate::i18n::tr_owned(
                    "own.appdata.added_to_contacts",
                ));
            }
            "p0_stranger_block" => {
                let Some(chat_id) = chat_id else {
                    return;
                };
                self.chats.set_blocked(chat_id, true);
                self.chats
                    .set_action_bar(chat_id, crate::store::models::ChatActionBarInfo::None);
                crate::ui::components::toast::success(crate::i18n::tr_owned(
                    "own.appdata.user_blocked",
                ));
                if delete_chat {
                    // 拉黑成功后再删会话（官方顺序：blockedPeers().block → deleteConversation），
                    // remove_from_chat_list = true 让会话移出所有列表，revoke = false 只删本端。
                    let queued = self.queue.push(
                        format!("p0_stranger_delete:{chat_id}"),
                        Priority::High,
                        crate::tdlib::api::td_api::delete_chat_history(chat_id, true, false),
                    );
                    if !queued {
                        crate::ui::components::toast::warning(crate::i18n::tr_owned(
                            "own.appdata.the_request_queue_is_busy_please_try_again_later",
                        ));
                    }
                }
            }
            "p0_stranger_delete" => {
                if let Some(chat_id) = chat_id {
                    // 会话已删除：关掉当前对话并收起指向它的资料页（官方 showBackFromStack）。
                    self.request_close_chat_after_removed(chat_id);
                }
            }
            "p0_stranger_dismiss" => {
                if let Some(chat_id) = chat_id {
                    self.chats
                        .set_action_bar(chat_id, crate::store::models::ChatActionBarInfo::None);
                }
            }
            "p0_stranger_unarchive" => {
                if let Some(chat_id) = chat_id {
                    self.chats.set_action_bar(
                        chat_id,
                        crate::store::models::ChatActionBarInfo::AddContact,
                    );
                    crate::ui::components::toast::success(crate::i18n::tr_owned(
                        "own.appdata.unarchived",
                    ));
                }
            }
            _ => {}
        }
    }

    pub(crate) fn handle_download_actions(
        &mut self,
        actions: Vec<crate::ui::overlays::downloads::DownloadAction>,
    ) {
        for action in actions {
            match action {
                crate::ui::overlays::downloads::DownloadAction::Cancel(file_id) => {
                    if let Some(request) = self.queue.cancel_download(file_id) {
                        self.send(request);
                        crate::ui::components::toast::info("已取消下载");
                    }
                }
                crate::ui::overlays::downloads::DownloadAction::Retry(file_id) => {
                    if self.queue.retry_download(file_id, self.clock) {
                        crate::ui::components::toast::info("已重新加入下载队列");
                    } else {
                        crate::ui::components::toast::warning(
                            "own.appdata.this_download_no_longer_exists_and_can_t_be_retried",
                        );
                    }
                }
                crate::ui::overlays::downloads::DownloadAction::Open(path) => {
                    // 风险文件先确认（安全模式 → 风险文件警告）。
                    self.open_local_file(path);
                }
                crate::ui::overlays::downloads::DownloadAction::Reveal(path) => {
                    if let Err(error) = crate::ui::overlays::downloads::reveal_path(&path) {
                        crate::ui::components::toast::error(error);
                    }
                }
                crate::ui::overlays::downloads::DownloadAction::DismissCompleted(file_id) => {
                    self.queue.dismiss_completed_download(file_id);
                }
                crate::ui::overlays::downloads::DownloadAction::ClearCompleted => {
                    let removed = self.queue.clear_completed_downloads();
                    if removed > 0 {
                        crate::ui::components::toast::info(format!(
                            "已清除 {removed} 条已完成记录"
                        ));
                    }
                }
                crate::ui::overlays::downloads::DownloadAction::DismissUpload(file_id) => {
                    // 只删展示，不取消上传：TDLib 没有取消上传的 API。
                    self.queue.dismiss_upload(file_id);
                }
                crate::ui::overlays::downloads::DownloadAction::Pause(file_id) => {
                    if let Some(request) = self.queue.set_download_paused(file_id, true) {
                        self.send(request);
                        crate::ui::components::toast::info("已暂停下载");
                    } else {
                        crate::ui::components::toast::warning(
                            "own.appdata.this_download_is_no_longer_in_progress",
                        );
                    }
                }
                crate::ui::overlays::downloads::DownloadAction::Resume(file_id) => {
                    if let Some(request) = self.queue.set_download_paused(file_id, false) {
                        self.send(request);
                        crate::ui::components::toast::info("已继续下载");
                    } else {
                        crate::ui::components::toast::warning(
                            "own.appdata.this_download_is_no_longer_in_progress",
                        );
                    }
                }
                crate::ui::overlays::downloads::DownloadAction::CancelAll => {
                    let requests = self.queue.cancel_all_downloads();
                    let count = requests.len();
                    for request in requests {
                        self.send(request);
                    }
                    if count > 0 {
                        crate::ui::components::toast::info(format!("已取消 {count} 个下载"));
                    }
                }
            }
        }
    }
}

/// 会话顶栏「更多」菜单：状态登记、动作分发与二次确认。
///
/// 菜单内容与显示条件在 crate::ui::pages::message::header_menu（纯函数 + 单测）；
/// 这里只负责把 App 的业务状态换算成 ChatMenuState，以及把菜单动作映射到既有方法。
/// 二次确认弹窗的状态放 ctx 临时数据（app.rs 里的字段不在本任务写作用域）。
fn header_menu_confirm_id() -> egui::Id {
    egui::Id::unique("tdeeeg-chat-header-menu-confirm")
}

/// 待确认的菜单动作（清空历史 / 退出 / 删除）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct HeaderMenuConfirm {
    chat_id: i64,
    action: crate::ui::pages::message::header_menu::HeaderMenuAction,
}

fn stranger_block_confirm_id() -> egui::Id {
    egui::Id::unique("tdeeeg-stranger-block-confirm")
}

/// 陌生人操作栏「屏蔽用户」的待确认动作。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct StrangerBlockConfirm {
    chat_id: i64,
    user_id: i64,
    /// 确认后是否同时删除会话（默认勾选）。
    delete_chat: bool,
}

/// `accountInfo.phone_number_country_code` → 国旗 emoji（ISO 两字母区域指示符）。
fn iso_flag(code: &str) -> String {
    let mut flag = String::new();
    for ch in code.chars().filter(char::is_ascii_alphabetic) {
        let Some(regional) =
            char::from_u32(0x1F1E6 + (ch.to_ascii_uppercase() as u32 - 'A' as u32))
        else {
            continue;
        };
        flag.push(regional);
    }
    flag
}

/// Android 系统返回键：顶栏「更多」菜单的二次确认弹窗是否打开。
pub(crate) fn chat_menu_confirm_open(ctx: &egui::Context) -> bool {
    ctx.data(|data| {
        data.get_temp::<HeaderMenuConfirm>(header_menu_confirm_id())
            .is_some()
            || data
                .get_temp::<StrangerBlockConfirm>(stranger_block_confirm_id())
                .is_some()
    })
}

/// 收起顶栏「更多」菜单的二次确认弹窗（不执行清空 / 退出 / 删除）。
pub(crate) fn dismiss_chat_menu_confirm(ctx: &egui::Context) {
    ctx.data_mut(|data| {
        data.remove_temp::<HeaderMenuConfirm>(header_menu_confirm_id());
        data.remove_temp::<StrangerBlockConfirm>(stranger_block_confirm_id());
    });
}

/// 把会话标题拆成「名 / 姓」两段（addContact 需要分开传）。
///
/// 添加联系人时直接预填对方资料里的 first_name / last_name；会话页只有标题时，
/// 按首个空白拆分：空格前算名，空格后的部分算姓，没有空格就整段算名。
fn split_contact_name_for_menu(title: &str) -> (String, String) {
    let title = title.trim();
    match title.split_once(char::is_whitespace) {
        Some((first, last)) => (first.trim().to_string(), last.trim().to_string()),
        None => (title.to_string(), String::new()),
    }
}

impl App {
    /// 会话顶栏「更多」菜单的判定状态（ShowMenu 读的那些字段）。
    ///
    /// - 类型：ChatItem.kind + basic_group_id + supergroup.is_channel（chat.Type 分支）；
    /// - 置顶 / 静音 / 未读：ChatItem.pinned / muted / unread + marked_as_unread；
    /// - 群主：MembershipStore 的成员身份（MemberStatus::Creator）；
    /// - 联系人 / 已注销 / 支持账号：users 表里对方的 UserInfo；
    /// - 翻译栏已收起：settings.translate.chat_bar_hidden（恢复入口）。
    fn chat_menu_state(
        &self,
        chat_id: i64,
    ) -> crate::ui::pages::message::header_menu::ChatMenuState {
        use crate::store::membership::MemberStatus;
        use crate::ui::pages::message::header_menu::{ChatMenuKind, ChatMenuState};
        let Some(item) = self.chat_by_id(chat_id) else {
            return ChatMenuState::new(ChatMenuKind::Private, chat_id);
        };
        let is_channel = item
            .supergroup_id
            .and_then(|id| self.membership.supergroup(id))
            .map(|info| info.is_channel)
            .unwrap_or(matches!(item.kind, ChatKind::Channel));
        let mut state = ChatMenuState::new(ChatMenuKind::from_chat(item, is_channel), chat_id);
        state.pinned = item.pinned;
        state.muted = item.muted;
        state.has_unread = item.unread > 0
            || item.marked_as_unread
            || item.unread_mention_count > 0
            || item.unread_reaction_count > 0;
        let supergroup_creator = item
            .supergroup_id
            .and_then(|id| self.membership.supergroup(id))
            .is_some_and(|info| matches!(info.status, MemberStatus::Creator { .. }));
        let basic_group_creator = item
            .basic_group_id
            .and_then(|id| self.membership.basic_group(id))
            .is_some_and(|info| matches!(info.status, MemberStatus::Creator { .. }));
        state.is_creator = supergroup_creator || basic_group_creator;
        if let Some(user_id) = item.user_id {
            if let Some(user) = self.users.get(&user_id) {
                state.is_contact = user.is_contact;
                state.deleted = user.deleted;
                state.is_support = user.is_support;
            }
        }
        // 「恢复翻译栏」：CanTranslate 通过（含源语言门控），且用户把本会话的翻译栏收起了。
        state.translate_bar_hidden = self.chat_translate_can_translate(chat_id)
            && self
                .settings
                .translate
                .chat_bar_hidden
                .get(&chat_id)
                .copied()
                .unwrap_or(false);
        state.dev_copy_json = self.settings.debug_copy_json();
        state
    }

    /// 每帧登记当前会话的菜单状态（会话切换时 header_menu 会自动收起旧菜单）。
    pub(super) fn sync_chat_header_menu(&self, ui: &egui::Ui, chat_id: i64) {
        crate::ui::pages::message::header_menu::set_state(ui.ctx(), self.chat_menu_state(chat_id));
    }

    /// 分发顶栏「更多」菜单的动作：全部复用既有实现，不新写业务。
    pub(super) fn dispatch_chat_header_menu(
        &mut self,
        ui: &egui::Ui,
        action: crate::ui::pages::message::header_menu::HeaderMenuAction,
    ) {
        use crate::ui::pages::message::header_menu::HeaderMenuAction;
        let Some(chat_id) = self.selected_chat else {
            return;
        };
        match action {
            HeaderMenuAction::None => {}
            HeaderMenuAction::Search => self.message_detail.search.open(Some(chat_id)),
            HeaderMenuAction::ShowTranslateBar => {
                self.settings
                    .translate
                    .chat_bar_hidden
                    .insert(chat_id, false);
                ui.ctx().request_repaint();
            }
            HeaderMenuAction::TogglePin => {
                let Some(item) = self.chat_by_id(chat_id).cloned() else {
                    return;
                };
                let source = self
                    .folder_tabs
                    .get(self.active_tab)
                    .map(|tab| tab.source)
                    .unwrap_or(crate::data::text::FolderSource::Main);
                self.set_chat_pinned(chat_id, source, item.archived, !item.pinned);
            }
            HeaderMenuAction::MarkRead => {
                if let Some(item) = self.chat_by_id(chat_id).cloned() {
                    self.mark_chat_read_state(&item, true);
                }
            }
            HeaderMenuAction::Mute => {
                self.set_chat_muted(chat_id, super::chat_list_actions::MUTE_FOREVER)
            }
            HeaderMenuAction::Unmute => self.set_chat_muted(chat_id, 0),
            HeaderMenuAction::AddToContacts => self.add_chat_menu_contact(chat_id, ui.ctx()),
            // 清空历史 / 退出 / 删除不可撤销：先弹统一 modal 确认。
            HeaderMenuAction::ClearHistory
            | HeaderMenuAction::LeaveChat
            | HeaderMenuAction::DeleteChat => {
                ui.ctx().data_mut(|data| {
                    data.insert_temp(
                        header_menu_confirm_id(),
                        HeaderMenuConfirm { chat_id, action },
                    );
                });
            }
            HeaderMenuAction::CopyJson => {
                self.request_copy_json(super::debug_json::CopyJsonTarget::Chat(chat_id));
            }
        }
    }

    /// 「添加到联系人」：TDLib addContact 要 phone_number + 名字，这里按会话标题拆名。
    fn add_chat_menu_contact(&mut self, chat_id: i64, ctx: &egui::Context) {
        use crate::tdlib::api::td_api as td;
        let Some(item) = self.chat_by_id(chat_id).cloned() else {
            return;
        };
        let Some(user_id) = item.user_id else {
            return;
        };
        let phone = self
            .users
            .get(&user_id)
            .and_then(|user| user.phone.clone())
            .unwrap_or_default();
        let (first, last) = split_contact_name_for_menu(&item.title);
        let contact = td::ImportedContact::importedContact {
            phone_number: phone,
            first_name: first,
            last_name: last,
            note: None,
        };
        self.send(
            td::add_contact(user_id, contact, false)
                .with_extra(&format!("chat_menu:add_contact:{user_id}")),
        );
        crate::ui::components::toast::success(crate::i18n::tr_owned(
            "own.appdata.added_to_contacts",
        ));
        ctx.request_repaint();
    }

    /// 确认后真正执行清空历史 / 退出 / 删除。
    fn run_chat_menu_confirm(
        &mut self,
        chat_id: i64,
        action: crate::ui::pages::message::header_menu::HeaderMenuAction,
    ) {
        use crate::ui::pages::message::header_menu::HeaderMenuAction;
        let Some(item) = self.chat_by_id(chat_id).cloned() else {
            return;
        };
        match action {
            HeaderMenuAction::ClearHistory => {
                if self.mock {
                    // 示例数据构建没有 TDLib 后端：给可见反馈，不做静默空操作。
                    crate::ui::components::toast::info("示例数据构建不支持清空历史");
                    return;
                }
                self.send(
                    crate::tdlib::api::td_api::delete_chat_history(chat_id, false, false)
                        .with_extra(&format!("chat_menu:clear_history:{chat_id}")),
                );
            }
            // 退出 / 删除复用会话列表右键菜单的同一实现（频道只 leaveChat、群组 leave + 清历史）。
            _ => self.delete_chat_from_list(&item),
        }
    }

    /// 顶栏「更多」菜单的二次确认弹窗（清空历史 / 退出 / 删除）。
    ///
    /// 走设置页统一的 kit::modal_dialog（遮罩 black/40 + 圆角 16 + 按钮条），
    /// 不在页面里自绘遮罩卡片。
    fn draw_chat_menu_confirm(&mut self, ctx: &egui::Context) {
        use crate::ui::components::settings_kit;
        let confirm = ctx.data(|data| data.get_temp::<HeaderMenuConfirm>(header_menu_confirm_id()));
        let Some(confirm) = confirm else {
            return;
        };
        let (title, body, primary_label) = Self::chat_menu_confirm_text(confirm.action);
        let outcome = settings_kit::modal_dialog(
            ctx,
            "chat-header-menu-confirm",
            &title,
            420.0,
            |ui: &mut egui::Ui| {
                ui.label(
                    egui::RichText::new(body)
                        .size(13.0)
                        .color(crate::theme::text_muted()),
                );
            },
            Some(|ui: &mut egui::Ui| -> settings_kit::ModalChoice {
                let mut choice = settings_kit::ModalChoice::None;
                if settings_kit::small_button(ui, &crate::i18n::tr_owned("Cancel"), false) {
                    choice = settings_kit::ModalChoice::Close;
                }
                if settings_kit::small_button(ui, &primary_label, true) {
                    choice = settings_kit::ModalChoice::Primary;
                }
                choice
            }),
        );
        if outcome.closed {
            ctx.data_mut(|data| data.remove_temp::<HeaderMenuConfirm>(header_menu_confirm_id()));
            return;
        }
        if outcome.primary {
            ctx.data_mut(|data| data.remove_temp::<HeaderMenuConfirm>(header_menu_confirm_id()));
            self.run_chat_menu_confirm(confirm.chat_id, confirm.action);
        }
    }

    /// 确认弹窗的标题 / 正文 / 主按钮文案。
    ///
    /// ClearHistory / DeleteChatUser；「退出」按群类型复用
    /// 在各自的条目文案里已经区分，确认框统一说「退出」）。
    fn chat_menu_confirm_text(
        action: crate::ui::pages::message::header_menu::HeaderMenuAction,
    ) -> (String, String, String) {
        use crate::ui::pages::message::header_menu::HeaderMenuAction;
        match action {
            HeaderMenuAction::ClearHistory => (
                crate::i18n::tr("ClearHistory", "ClearHistory"),
                crate::i18n::tr_owned(
                    "own.appdata.are_you_sure_you_want_to_clear_this_chat_s_history_this_can_t_be",
                ),
                crate::i18n::tr_owned("Clear"),
            ),
            HeaderMenuAction::LeaveChat => (
                crate::i18n::tr("LeaveMegaMenu", "own.appdata.leave"),
                crate::i18n::tr_owned(
                    "own.appdata.you_won_t_receive_messages_from_this_chat_after_leaving",
                ),
                crate::i18n::tr_owned("own.appdata.leave"),
            ),
            HeaderMenuAction::DeleteChat => (
                crate::i18n::tr("DeleteChatUser", "DeleteChatUser"),
                crate::i18n::tr_owned(
                    "own.appdata.the_chat_will_be_removed_from_the_list_after_deleting",
                ),
                crate::i18n::tr("Delete", "Delete"),
            ),
            _ => (
                crate::i18n::tr_owned("Confirm"),
                String::new(),
                crate::i18n::tr_owned("Confirm"),
            ),
        }
    }
}

/// 上翻补页的预取余量（视口高度的比例）。
///
/// 正常上滚的途中换掉整段内容与行高，列表看起来在跳。现在只留 50% 视口（最少
/// 120pt）的提前量，顶部 sentinel 进视口仍然立即触发。
const OLDER_PREFETCH_RATIO: f32 = 0.5;
/// 预取余量的下限（pt）：视口很矮时也留一点提前量。
const OLDER_PREFETCH_MIN: f32 = 120.0;

fn older_prefetch_margin(viewport_height: f32) -> f32 {
    (viewport_height * OLDER_PREFETCH_RATIO).max(OLDER_PREFETCH_MIN)
}

/// 是否该请求上一页：顶部 sentinel 已经进视口（精确信号），或者滚动偏移已经进入
/// 「快到顶部」的余量区 [`older_prefetch_margin`]。
fn wants_older(offset: f32, viewport_height: f32, sentinel_visible: bool) -> bool {
    sentinel_visible || offset <= older_prefetch_margin(viewport_height)
}
