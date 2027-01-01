//! UI 组件与共享业务层的桥接。
//!
//! 新迁移组件只输出动作枚举；本文件把动作映射到 App/TDLib 业务方法，
//! 避免 egui_ui.rs 继续膨胀，也为后续前后端进程拆分保留清晰边界。

use super::chat_attachments::ComposedContent;
use super::*;
use crate::ui::overlays::p0::{P0Action, P0Data};
use crate::ui::pages::message::actions::MessageAction;
use crate::ui::pages::message::schedule_dialog::{ScheduleRequest, ScheduledMessageView};
use crate::ui::pages::profile::ProfileUiAction;
use eframe::egui::{Rect, Ui};

impl App {
    /// 点击消息里的 bot 命令（`/start` 之类）。
    ///
    /// 设置 → 外观 → 聊天页面 → 点击机器人命令添加到输入框：
    /// 开着 → 插进输入框最前面（空格分隔，不发送）；关着 → 复制命令原文。
    fn handle_bot_command_click(&mut self, ctx: &egui::Context, command: String) {
        if self.settings.appearance_extra.bot_command_insert {
            let leading = self
                .draft
                .len()
                .saturating_sub(self.draft.trim_start().len());
            if leading > 0 {
                self.composer_replace_range(0..leading, "", None);
            }
            let inserted = self.composer_replace_range(0..0, &format!("{command} "), None);
            ui::pages::message::input::set_composer_cursor(
                ctx,
                &self.draft,
                inserted.end..inserted.end,
                true,
            );
            crate::ui::components::toast::info(format!("已插入输入框：{command}"));
            return;
        }
        crate::ui::components::toast::info(format!("已复制命令：{command}"));
        ctx.copy_text(command);
    }

    /// 账户菜单里的「个人资料」：宽屏打开右栏资料页；窄屏 / 手机单栏回到个人资料根 tab。
    ///
    /// 窄屏下不能只调 `open_profile`：那只会塞一个资料页，路由仍停在原来的 tab；
    /// 从详情页返回个人资料根页走反向转场，根 tab 间直接切换。
    pub(crate) fn open_own_profile_from_account_menu(&mut self, ctx: &egui::Context) {
        if self.narrow_layout(ctx) {
            self.request_page_transition(
                crate::ui::layout::page_transition::Direction::Back,
                |app| app.switch_to_mobile_profile_root_from_detail(),
            );
        } else {
            let p = self.profile.clone();
            let photo = self.self_photo.clone();
            let profile = profile_store::for_self(&p, photo, self.self_user_id);
            self.open_profile(profile);
        }
        self.account_menu_open = false;
    }

    /// 每帧渲染新组件并处理动作。返回是否需要立即重绘。
    pub(crate) fn render_ui_bridge(&mut self, ui: &mut Ui, message_area: Rect) -> bool {
        // 翻译展示层的补充快照：右键菜单是否出现「翻译」+ 目标语言名（按 12 项目录算）。
        // 必须在消息（右键菜单）之前写。
        crate::ui::pages::message::translation::set_meta(
            ui.ctx(),
            self.settings.net_extra.show_translate_button,
            crate::translate::target_label(
                self.settings.translate.target,
                self.settings.language.index,
            )
            .to_string(),
        );
        // 右键翻译 15s 无回包 → 失败 + toast（不能永远转圈）。
        crate::ui::pages::message::translation::tick();
        let mut busy = self.tick_media(ui);
        busy |= self.tick_avatar_viewer(ui);
        // 内部链接的异步回包可能带回外链（tg:// → http）：本帧交给系统浏览器。
        if let Some(url) = self.pending_open_url.take() {
            Self::open_external_link(ui.ctx(), &url);
        }

        // 会话列表右键菜单宿主（task-16 契约）：行渲染时只登记请求（ui::pages::chat_list 的
        // thread_local），这里在列表渲染之后同帧出菜单，并把动作分发给业务层。
        let chat_menu_source = self
            .folder_tabs
            .get(self.active_tab)
            .map(|tab| tab.source)
            .unwrap_or(crate::ui::pages::chat_list::FolderSource::Main);
        let chat_menu_input = crate::ui::pages::chat_list::ChatListMenuInput {
            source: chat_menu_source,
            folders: &self.chat_folders,
            copy_json: self.settings.debug_copy_json(),
        };
        if let Some(action) =
            crate::ui::pages::chat_list::show_chat_context_menu(ui, &chat_menu_input)
        {
            self.dispatch_chat_list_menu_action(action);
        }
        for event in crate::ui::pages::message::take_events(ui.ctx()) {
            self.handle_message_ui_event(event, ui.ctx());
        }
        if let Some(request) = self.pending_poll_option_menu.take() {
            self.open_poll_option_menu(ui.ctx(), request);
        }
        for event in crate::ui::pages::message::media::take_action_events(ui.ctx()) {
            self.handle_media_action(event);
        }
        // 消息正文里点了 bot 命令（`/start` 之类）：插入输入框还是复制原文，见设置。
        for command in crate::ui::pages::message::rich::inline::take_bot_commands(ui.ctx()) {
            self.handle_bot_command_click(ui.ctx(), command);
        }
        // 地图（富文本地图块 + 位置消息）：绘制时登记了 getMapThumbnailFile 请求，这里统一发出去。
        for request in crate::ui::pages::message::map_view::take_requests(ui.ctx()) {
            self.request_map_thumbnail(request);
        }
        // custom emoji 平铺/内联绘制时登记了未缓存 id（消息文本 / 资料页 hero）：
        // 这里统一走 custom emoji 下载调度，打开页面后按需补齐。
        self.pump_sticker_outlines();
        let missing_custom_emojis = crate::ui::components::emoji::take_missing_custom_emojis();
        if !missing_custom_emojis.is_empty() {
            self.ensure_custom_emojis(missing_custom_emojis);
        }
        for event in crate::ui::pages::message::file::take_events(ui.ctx()) {
            use crate::ui::pages::message::file::AudioUiEvent;
            match event {
                AudioUiEvent::Toggle { message_id } => self.toggle_audio_message(message_id),
                AudioUiEvent::ToggleRichVoice {
                    message_id,
                    source_key,
                    file_id,
                } => self.toggle_rich_voice(message_id, source_key, file_id),
                AudioUiEvent::Seek { message_id, ratio } => {
                    self.seek_audio_message(message_id, ratio)
                }
            }
        }

        if self.account_menu_open {
            // 两种头像模式的锚点都是窗口左下角；不按头像矩形计算锚点。
            let active = self.active_account_id().to_owned();
            let rows: Vec<crate::ui::overlays::account_menu::AccountMenuRow> = self
                .accounts()
                .iter()
                .map(|record| {
                    let photo = if record.id == active {
                        self.self_photo.clone()
                    } else {
                        self.account_photo(&record.id)
                    };
                    crate::ui::overlays::account_menu::AccountMenuRow::from_record(
                        record, &active, photo,
                    )
                })
                .collect();
            // 窄屏 / 手机单栏走新的账号切换浮层（右上卡片 + 右下「个人资料」胶囊）；
            // 桌面宽屏仍保持原来的左下角菜单布局与行为。
            let actions = if self.narrow_layout(ui.ctx()) {
                crate::ui::overlays::account_menu::show_mobile(
                    ui,
                    &rows,
                    &self.profile,
                    self.self_photo.as_ref(),
                    self.settings.appearance_extra.liquid_glass,
                )
            } else {
                crate::ui::overlays::account_menu::show(
                    ui,
                    &rows,
                    &self.profile,
                    self.self_photo.as_ref(),
                    crate::theme::is_dark(),
                )
            };
            for action in actions {
                match action {
                    crate::ui::overlays::account_menu::AccountMenuAction::OpenProfile => {
                        self.open_own_profile_from_account_menu(ui.ctx());
                    }
                    crate::ui::overlays::account_menu::AccountMenuAction::Switch(id) => {
                        if let Err(error) = self.switch_account(&id) {
                            crate::ui::components::toast::error(error);
                        }
                        self.account_menu_open = false;
                    }
                    crate::ui::overlays::account_menu::AccountMenuAction::Add => {
                        self.account_menu_open = false;
                        self.open_add_account();
                    }
                    crate::ui::overlays::account_menu::AccountMenuAction::Remove(id) => {
                        if let Err(error) = self.remove_inactive_account(&id) {
                            crate::ui::components::toast::error(error);
                        }
                        self.account_menu_open = false;
                    }
                    crate::ui::overlays::account_menu::AccountMenuAction::Close => {
                        self.account_menu_open = false;
                    }
                    crate::ui::overlays::account_menu::AccountMenuAction::ToggleTheme {
                        origin,
                    } => {
                        // AccountMenu：太阳 / 月亮按钮切明暗，菜单保持打开
                        self.toggle_theme(ui.ctx(), origin);
                    }
                }
            }
        }

        // 调试钩子（验收用）：TD_EMOJI_MEDIA=1 启动即打开输入框表情面板，
        // TD_EMOJI_PANE=emoji|sticker|gif 直达对应pane（demo 截图）。
        if std::env::var_os("TD_EMOJI_MEDIA").is_some() && !self.emoji_media.debug_opened {
            self.emoji_media.debug_opened = true;
            let anchor = Rect::from_min_size(
                egui::pos2(message_area.right() - 54.0, message_area.bottom() - 56.0),
                egui::vec2(28.0, 28.0),
            );
            self.open_composer_emoji(anchor);
            let pane = match std::env::var("TD_EMOJI_PANE").as_deref() {
                Ok("sticker") => {
                    Some(crate::ui::overlays::emoji_picker::media_contract::MediaPane::Sticker)
                }
                Ok("gif") => {
                    Some(crate::ui::overlays::emoji_picker::media_contract::MediaPane::Gif)
                }
                _ => None,
            };
            if pane.is_some() {
                self.handle_emoji_media_action(
                    ui.ctx(),
                    crate::ui::overlays::emoji_picker::media_contract::MediaAction::ShowPane(pane),
                );
            }
        }
        // 贴纸 / GIF pane：按需请求 TDLib 元数据、同步下载状态（只在 picker 开着时跑）。
        self.emoji_media_sync();
        if let Some(mut picker) = self.emoji_picker.take() {
            // 贴纸集分页是异步补进来的：打开之后新加载的组必须推回 picker，
            if picker.custom_groups_signature() != self.emoji_groups_signature() {
                picker.set_custom_groups(self.emoji_picker_groups());
            }
            let custom_renderer = super::custom_emoji::AppCustomEmojiRenderer;
            let options = crate::ui::overlays::emoji_picker::PickerOptions {
                loading: self.emoji_search().loading,
                load_more: true,
                composer_bounds: Some(message_area),
                custom_renderer: Some(&custom_renderer),
                media: self.emoji_media.pane.as_ref(),
                media_renderer: Some(&self.emoji_media.renderer),
                mobile: self.mobile_picker_layout(ui.ctx()),
                ..Default::default()
            };
            let actions =
                crate::ui::overlays::emoji_picker::show_overlay(ui.ctx(), &mut picker, &options);
            // Close 由 handle_emoji_action 把 self.emoji_picker 置空；这里必须
            // 尊重它，否则每次都会把刚关掉的选择器又塞回去（点空白/Esc 关不掉）。
            let mut close_requested = false;
            for action in actions {
                if matches!(action, crate::ui::overlays::emoji_picker::Action::Close) {
                    close_requested = true;
                }
                self.handle_emoji_action(ui.ctx(), &mut picker, action);
            }
            // picker 内部产生的贴纸 / GIF 动作（不塞进 Action 枚举，避免破坏其它 host 的 match）。
            for action in picker.take_media_actions() {
                self.handle_emoji_media_action(ui.ctx(), action);
            }
            if !close_requested
                && (picker.host == crate::ui::overlays::emoji_picker::Host::Composer
                    || picker.host == crate::ui::overlays::emoji_picker::Host::Folder
                    || matches!(
                        picker.host,
                        crate::ui::overlays::emoji_picker::Host::Reaction { .. }
                    )
                    || picker.host == crate::ui::overlays::emoji_picker::Host::Status)
            {
                self.emoji_picker = Some(picker);
            }
        }

        let scheduled: Vec<ScheduledMessageView> = self
            .selected_chat
            .and_then(|chat_id| self.chat_actions.scheduled.get(&chat_id))
            .map(|messages| {
                messages
                    .iter()
                    .map(|message| ScheduledMessageView {
                        id: message.id,
                        preview: message.text.clone(),
                        send_at: message.scheduling_state.as_ref().and_then(|state| {
                            match state.get("@type").and_then(serde_json::Value::as_str) {
                                Some("messageSchedulingStateSendAtDate")
                                | Some("messageSchedulingStateSendWhenVideoProcessed") => {
                                    state.get("send_date").and_then(serde_json::Value::as_i64)
                                }
                                _ => None,
                            }
                        }),
                        send_when_online: message
                            .scheduling_state
                            .as_ref()
                            .and_then(|state| state.get("@type"))
                            .and_then(serde_json::Value::as_str)
                            == Some("messageSchedulingStateSendWhenOnline"),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let message_ids: std::collections::HashSet<i64> =
            self.messages.iter().map(|message| message.id).collect();
        self.p0_ui.selection.retain(&message_ids);
        // 回应胶囊画到的 emoji 还没有动画：补发 getEmojiReaction（每个 emoji 只问一次）。
        // 必须在下面那些「借用 self 字段」的局部变量（forward_chats / data）之前做，
        // 否则 &mut self 与 &self.chats 冲突。
        for emoji in crate::ui::components::emoji::take_missing_reaction_anims() {
            self.ensure_reaction_anim(&emoji);
        }
        // 会话数据每帧重建：只借引用，不克隆 ChatItem（H11）。
        let mut chats: Vec<&crate::store::models::ChatItem> = self.chats.sorted();
        for chat in &self.archived_chats {
            if !chats.iter().any(|item| item.id == chat.id) {
                chats.push(chat);
            }
        }
        // 转发候选单独过滤：没有发言权限的频道 / 受限群 / 只读广播群等不能再被选中。
        // 完整列表仍交给删除弹窗查当前会话类型，不能把这里过滤后的列表当成全局会话表。
        let forward_chats: Vec<&crate::store::models::ChatItem> = chats
            .iter()
            .copied()
            .filter(|chat| self.can_forward_to_chat(chat.id))
            .collect();
        // 需要先选话题的目标：优先用话题模式（supergroup 回包后才知道），
        // 再退回会话自身的论坛 / 频道私信标记，避免目标列表把两段式入口当成普通会话。
        let forward_topic_chats: Vec<i64> = forward_chats
            .iter()
            .filter_map(|chat| {
                // 只读已缓存的话题模式；真正点开目标时再由 topic_mode 按需拉 supergroup。
                let mode = self.topics.modes.get(&chat.id).copied();
                (chat.is_forum_group()
                    || chat.is_direct_messages_group
                    || mode.is_some_and(|info| info.is_direct_messages || !info.mode.is_none()))
                .then_some(chat.id)
            })
            .collect();
        // 私聊对方的显示名（删除弹窗「同时为 XXX 删除」用；群 / 频道 / 收藏为 None）。
        let peer_name = self
            .selected_chat
            .and_then(|id| self.chat_by_id(id))
            .filter(|chat| matches!(chat.kind, crate::store::models::ChatKind::Private))
            .and_then(|chat| chat.user_id)
            .and_then(|user_id| self.users.get(&user_id))
            .map(|user| user.display());
        // 转发弹窗当前展开的论坛目标：只借该会话已加载的话题列表给 P0 绘制。
        let forward_topic_chat = match self.p0_ui.dialog.as_ref() {
            Some(crate::ui::overlays::p0::P0Dialog::Forward(draft)) => {
                draft.topic_chat.or(draft.topic_last)
            }
            _ => None,
        };
        // 从本帧完整会话表取（含归档），避免在这里再借整个 self。
        let forward_topic_chat_item =
            forward_topic_chat.and_then(|id| chats.iter().copied().find(|chat| chat.id == id));
        let forward_topic_title = forward_topic_chat_item
            .map(|chat| chat.title.as_str())
            .unwrap_or_default();
        let forward_topic_is_forum =
            forward_topic_chat_item.is_some_and(|chat| chat.is_forum_group());
        let forward_topic_list = forward_topic_chat.and_then(|id| self.topics.lists.get(&id));
        let forward_topic_items = forward_topic_list
            .map(|list| list.items.as_slice())
            .unwrap_or(&[]);
        let forward_topic_loading = forward_topic_list.is_some_and(|list| list.loading);
        // 待写剪贴板的内容（消息链接等 TDLib 回包产物）：拿到 Context 的这一帧统一复制。
        for text in std::mem::take(&mut self.clipboard_pending) {
            ui.ctx().copy_text(text);
        }
        let data = P0Data {
            contacts: &self.contacts,
            membership: Some(&self.membership),
            chats: &chats,
            forward_chats: &forward_chats,
            forward_topic_title,
            forward_topic_chats: &forward_topic_chats,
            forward_topic_is_forum,
            forward_topic_items,
            forward_topic_loading,
            messages: &self.messages,
            scheduled: &scheduled,
            selected_chat: self.selected_chat,
            // 转发目标行的头像圆角跟随外观设置（与对话列表同一口径）。
            settings: Some(&self.settings),
            peer_name,
            scheduled_loading: false,
            message_area: Some(message_area),
            now: unix_now(),
            // 清单弹窗的 Premium 横幅用：与菜单锁同源（composer_premium）。
            is_premium: self.composer_premium(),
        };
        let actions = self.p0_ui.render(ui.ctx(), &data);
        for action in actions {
            self.handle_p0_action(ui.ctx(), action);
        }
        // 贴纸包详情（点击贴纸消息打开）：添加 / 分享 / 复制链接。
        let sticker_actions = self.sticker_set.show(ui.ctx());
        for action in sticker_actions {
            self.handle_sticker_set_action(action);
        }
        // 「发送位置」弹窗里的地图是**在 p0 渲染时**才登记请求的，而上面那次 flush 在
        // p0 之前，取不到它。这里补一次：否则拖动 / 缩放换出来的新 tile 要等下一帧
        // 被别的 flush 捎走，弹窗里会先空白一帧（失败退避时甚至一直不重试）。
        for request in crate::ui::pages::message::map_view::take_requests(ui.ctx()) {
            self.request_map_thumbnail(request);
        }
        // 翻译弹窗（settings.translate.mode == 0）画在 P0 浮层之后，遮罩盖住整窗。
        self.draw_translate_dialog(ui.ctx());

        if let Some(card) = self.sender_card.clone() {
            let anchor = self.sender_card_anchor.unwrap_or(message_area);
            for action in crate::ui::overlays::account_menu::show_sender_card(
                ui,
                &card,
                anchor,
                self.sender_card_just_opened,
            ) {
                match action {
                    crate::ui::overlays::account_menu::SenderCardAction::Close => {
                        self.sender_card = None
                    }
                    crate::ui::overlays::account_menu::SenderCardAction::CopyText(text) => {
                        super::helpers::copy_text_feedback(ui.ctx(), text);
                    }
                    crate::ui::overlays::account_menu::SenderCardAction::Mention(text) => {
                        let range =
                            ui::pages::message::input::composer_selection(ui.ctx(), &self.draft);
                        let inserted = self.composer_replace_range(range, &text, None);
                        ui::pages::message::input::set_composer_cursor(
                            ui.ctx(),
                            &self.draft,
                            inserted.end..inserted.end,
                            true,
                        );
                        self.sender_card = None;
                    }
                    crate::ui::overlays::account_menu::SenderCardAction::OpenProfile => {
                        let id = card.id_text.trim().to_owned();
                        self.sender_card = None;
                        if let Ok(id) = id.parse::<i64>() {
                            // 正数 = 用户资料页，负数 = 频道 / 群组资料页。
                            self.open_sender_profile(id);
                        }
                    }
                }
            }
            self.sender_card_just_opened = false;
        }

        // 音乐覆盖层在 App::ui 根布局尾部渲染，确保 Frost 能抓到完整窗口背景。
        busy
    }

    fn handle_emoji_action(
        &mut self,
        ctx: &egui::Context,
        picker: &mut crate::ui::overlays::emoji_picker::PickerState,
        action: crate::ui::overlays::emoji_picker::Action,
    ) {
        use crate::ui::overlays::emoji_picker::{Action, Host};
        match action {
            Action::Select { host, value } => match host {
                Host::Composer => {
                    let Some(text) = self.composer_emoji_text(&value) else {
                        crate::ui::components::toast::warning(
                            "own.appdata.custom_emoji_are_still_loading_try_again_in_a_moment",
                        );
                        return;
                    };
                    let range = ui::pages::message::input::composer_selection(ctx, &self.draft);
                    let inserted = self.composer_replace_range(range, &text, value.as_custom());
                    ui::pages::message::input::set_composer_cursor(
                        ctx,
                        &self.draft,
                        inserted.end..inserted.end,
                        false,
                    );
                    self.record_emoji_used(&value);
                }
                Host::Status => {
                    if let Some(id) = value.as_custom() {
                        self.set_profile_emoji_status(Some(id));
                        self.record_emoji_used(&value);
                        self.emoji_picker = None;
                    }
                }
                Host::Reaction { message_id } => {
                    self.set_message_reaction(message_id, &value);
                    self.record_emoji_used(&value);
                    self.emoji_picker = None;
                }
                Host::Folder => {
                    if let Some(text) = value.as_unicode() {
                        self.settings.storage_extra.folder_draft.icon_name = text.to_owned();
                        self.record_emoji_used(&value);
                        self.emoji_picker = None;
                    }
                }
            },
            Action::ClearStatus { .. } => {
                self.set_profile_emoji_status(None);
                self.emoji_picker = None;
            }
            Action::Search { generation, query } => self.search_emoji_cloud(&query, generation),
            Action::Category { .. } => {}
            Action::SkinTone { tone } => self.settings.emoji.set_skin_tone(tone),
            Action::ClearRecent => self.settings.emoji.recent.clear(),
            Action::LoadMore => self.load_more_emoji_groups(),
            Action::Close => {
                // 只有 Composer 面板被「点空白 / 关闭钮」关掉，才把同帧输入条的表情钮点击
                // 当成 toggle-off；其它 host（回应 / 资料状态）关掉不应吞掉输入条这次点击。
                let was_composer = picker.host == Host::Composer;
                self.emoji_picker = None;
                self.emoji_picker_closed_this_frame = was_composer;
            }
        }
        let _ = picker;
    }

    fn handle_p0_action(&mut self, ctx: &egui::Context, action: P0Action) {
        match action {
            P0Action::Close => self.p0_ui.close_dialog(),
            P0Action::OpenNewGroup => self.p0_ui.open_new_group(),
            P0Action::OpenNewChannel => self.p0_ui.open_new_channel(),
            P0Action::OpenChat(chat_id) => {
                self.p0_ui.close_dialog();
                self.request_page_transition(
                    crate::ui::layout::page_transition::Direction::Forward,
                    move |app| app.open_chat(chat_id),
                );
            }
            P0Action::CreateGroup {
                title, member_ids, ..
            } => {
                self.create_group(title, member_ids);
                self.p0_ui.close_dialog();
            }
            P0Action::CreateChannel { title, .. } => {
                self.create_channel(title, Vec::new());
                self.p0_ui.close_dialog();
            }
            P0Action::SendContact { chat_id, user_id } => {
                // 提交端权限复核（V1 第二层防御）+ 只有成功才关弹窗（V3 不静默失败）。
                if self.composer_check_content_allowed(chat_id, ComposedContent::Contact) {
                    let result = self.send_contact(chat_id, user_id);
                    self.finish_p0_send(result);
                }
            }
            P0Action::SendLocation {
                chat_id,
                latitude,
                longitude,
                caption,
                live_period,
            } => {
                if self.composer_check_content_allowed(chat_id, ComposedContent::Location) {
                    let result =
                        self.send_location(chat_id, latitude, longitude, caption, live_period);
                    self.finish_p0_send(result);
                }
            }
            P0Action::SendChecklist {
                chat_id,
                title,
                tasks,
                others_can_add_tasks,
                others_can_mark_tasks_as_done,
            } => {
                if self.composer_check_content_allowed(chat_id, ComposedContent::Checklist) {
                    let result = self.send_checklist(
                        chat_id,
                        title,
                        tasks,
                        others_can_add_tasks,
                        others_can_mark_tasks_as_done,
                    );
                    self.finish_p0_send(result);
                }
            }
            P0Action::PollPickMedia {
                chat_id,
                target,
                kind,
            } => {
                // 弹窗要的是本地媒体：这里开系统文件对话框，选完写回 pending_poll_media，
                // 下一帧弹窗自己取走。取消 / 选错类型都给可见反馈（V3）。
                let _ = chat_id;
                self.poll_pick_media(target, kind);
            }
            P0Action::PollPreviewMedia { path, kind, title } => match kind {
                crate::ui::overlays::p0::PollPreviewKind::Photo => {
                    self.open_local_image(&path, &title);
                }
                crate::ui::overlays::p0::PollPreviewKind::Video => {
                    self.open_local_video(&path, &title);
                }
                crate::ui::overlays::p0::PollPreviewKind::Audio => {
                    self.play_local_audio(&path, &title);
                }
            },
            P0Action::CreatePoll { chat_id, draft } => {
                if self.composer_check_content_allowed(chat_id, ComposedContent::Poll) {
                    let result = self.send_poll(
                        chat_id,
                        draft.question,
                        draft.description,
                        draft.options,
                        draft.anonymous,
                        draft.multiple,
                        draft.quiz,
                        draft.allow_adding,
                        draft.allow_revoting,
                        draft.shuffle,
                        draft.duration,
                        draft.hide_results,
                        (!draft.solution.trim().is_empty()).then(|| draft.solution.clone()),
                        draft.correct_option,
                        // 频道专属两项（非频道时 UI 已清零）。
                        draft.members_only,
                        draft.country_codes,
                        // 简介媒体 + 每个选项的媒体（TDLib inputMessagePoll.media /
                        // inputPollOption.media）。
                        draft.media,
                        draft.option_media,
                    );
                    self.finish_p0_send(result);
                }
            }
            P0Action::SetSchedule { request, .. } => {
                self.composer_set_schedule(Some(schedule_value(request)));
                self.p0_ui.close_dialog();
            }
            P0Action::LoadScheduled { chat_id } => self.get_scheduled_messages(chat_id),
            P0Action::ScheduledSendNow {
                chat_id,
                message_id,
            } => {
                let _ = self.edit_scheduled_message(chat_id, message_id, None);
                self.p0_ui.close_dialog();
            }
            P0Action::ScheduledReschedule {
                chat_id,
                message_id,
                request,
            } => {
                let _ =
                    self.edit_scheduled_message(chat_id, message_id, Some(schedule_value(request)));
                self.p0_ui.close_dialog();
            }
            P0Action::ScheduledDelete {
                chat_id,
                message_id,
            } => {
                let _ = self.delete_scheduled_message(chat_id, message_id);
                self.p0_ui.close_dialog();
            }
            P0Action::Forward {
                chat_ids,
                topics,
                message_ids,
                comment,
                options,
            } => {
                self.forward_shared_messages(
                    &chat_ids,
                    &topics,
                    &message_ids,
                    &comment,
                    &options,
                    None,
                );
                self.p0_ui.clear_selection();
                self.p0_ui.close_dialog();
            }
            P0Action::LoadForwardTopics { chat_id } => {
                let is_direct_messages = self.topic_mode(chat_id).is_direct_messages
                    || self
                        .chat_by_id(chat_id)
                        .is_some_and(|chat| chat.is_direct_messages_group);
                self.ensure_topic_list(chat_id, is_direct_messages);
            }
            P0Action::ShareLink {
                chat_ids,
                topics,
                link,
                comment,
            } => {
                self.share_sticker_link(&chat_ids, &topics, &link, &comment);
                self.p0_ui.close_dialog();
            }
            P0Action::OpenForwardSchedule {
                chat_ids,
                topics,
                message_ids,
                comment,
                options,
            } => {
                let chat_ids = self.allowed_forward_targets(&chat_ids);
                if !chat_ids.is_empty() && !message_ids.is_empty() {
                    self.p0_ui.open_forward_schedule(
                        chat_ids,
                        topics,
                        message_ids,
                        comment,
                        options,
                        unix_now(),
                    );
                }
            }
            P0Action::ShareScheduled {
                chat_ids,
                topics,
                message_ids,
                comment,
                mut options,
                request,
            } => {
                options.silent |= request.silent();
                self.forward_shared_messages(
                    &chat_ids,
                    &topics,
                    &message_ids,
                    &comment,
                    &options,
                    Some(&request),
                );
                self.p0_ui.clear_selection();
                self.p0_ui.close_dialog();
            }
            P0Action::Delete(request) => {
                self.submit_delete(request);
                self.p0_ui.clear_selection();
                self.p0_ui.close_dialog();
            }
            P0Action::Pin {
                id,
                disable_notification,
            } => {
                self.pin_message(id, disable_notification);
                self.p0_ui.close_dialog();
            }
            P0Action::Unpin { id } => {
                self.unpin_message(id);
                self.p0_ui.close_dialog();
            }
            P0Action::Report {
                id,
                reason,
                comment,
            } => {
                self.report_message(id, reason.key().to_owned(), comment);
                self.p0_ui.close_dialog();
            }
            P0Action::Translate { id } => {
                // 三种展示模式共用一条链路：弹窗模式在这里开弹窗，其余直接请求译文。
                self.translate_from_menu(ctx, id);
            }
            P0Action::Message(action) => self.handle_message_action(ctx, action),
        }
    }

    /// P0 发送类动作的统一收尾（AGENTS.md V3）：成功才关弹窗；
    /// 失败 toast 中文原因并保留弹窗，用户可以直接改内容 / 重试，而不是「弹窗消失但没发出去」。
    fn finish_p0_send(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => self.p0_ui.close_dialog(),
            Err(reason) => crate::ui::components::toast::error(reason),
        }
    }

    /// 翻译弹窗（settings.translate.mode == 0）的每帧绘制 + 动作回收。
    ///
    /// 状态在 `ui::pages::message::translation` 的 ctx 临时数据里（不占 App 字段，
    /// 也不改 `ui_messages.rs`）；这里只负责把用户选择落库并重新请求。
    fn draw_translate_dialog(&mut self, ctx: &egui::Context) {
        use crate::ui::pages::message::translation::{self, DialogEvent};
        // 切会话就关掉旧弹窗（消息 id 只在会话内有意义）；同会话内消息被删也保留，
        // 弹窗里的原文快照仍然可读，不要因为消息暂时不在窗口里就闪一下消失。
        if let Some(chat_id) = translation::dialog_chat_id(ctx) {
            if self.selected_chat != Some(chat_id) {
                translation::close_dialog(ctx);
            }
        }
        let Some(event) = translation::draw_dialog(ctx, self.settings.translate.target) else {
            return;
        };
        match event {
            DialogEvent::Close => translation::close_dialog(ctx),
            DialogEvent::Copy(text) => {
                ctx.copy_text(text);
                crate::ui::components::toast::success("译文已复制");
            }
            DialogEvent::Retranslate { message_id, target } => {
                // 换目标语言重译：目标语言落库 → 清旧译文 → 重新请求（弹窗保持打开）。
                self.settings.translate.target = target;
                if let Some(chat_id) = self.selected_chat {
                    self.chat_actions.remove_translation(chat_id, message_id);
                }
                self.translate_message(message_id);
            }
            DialogEvent::ShowOriginal(message_id) => {
                translation::forget(message_id);
                if let Some(chat_id) = self.selected_chat {
                    self.chat_actions.remove_translation(chat_id, message_id);
                }
                translation::close_dialog(ctx);
            }
            DialogEvent::Calibrate(message_id) => self.ai_calibrate_message(message_id),
        }
    }

    pub(super) fn handle_message_action(&mut self, ctx: &egui::Context, action: MessageAction) {
        match action {
            MessageAction::Reaction { id, anchor } => self.open_reaction_picker(id, anchor),
            MessageAction::ReactQuick { id, emoji } => self.set_message_reaction(id, &emoji),
            MessageAction::CopyLink(id) => {
                if let Some(chat_id) = self.selected_chat {
                    let extra = format!("msg_link:{chat_id}:{id}");
                    let _ = self.queue.push(
                        extra.clone(),
                        Priority::Normal,
                        crate::tdlib::api::td_api::get_message_link(
                            chat_id,
                            id,
                            0,
                            0,
                            String::new(),
                            false,
                            false,
                        )
                        .with_extra(&extra),
                    );
                }
            }
            MessageAction::OpenLink(url) => self.open_link(ctx, &url),
            MessageAction::CopyLinkUrl(url) => {
                ctx.copy_text(url);
                crate::ui::components::toast::success(crate::i18n::tr_owned("LinkCopied"));
            }
            MessageAction::Save(id) => {
                if let (Some(chat_id), Some(saved_id)) = (self.selected_chat, self.self_user_id) {
                    let _ = self.queue.push(
                        format!("msg_save:{chat_id}:{id}"),
                        Priority::Normal,
                        crate::tdlib::api::td_api::forward_messages(
                            saved_id,
                            chat_id,
                            vec![id],
                            false,
                            false,
                        ),
                    );
                    crate::ui::components::toast::success("own.common.saved_to_saved_messages");
                }
            }
            MessageAction::SaveToDownloads { id, file_id } => {
                self.save_message_file_to_downloads(id, file_id);
            }
            MessageAction::Viewers(id) => {
                if let Some(chat_id) = self.selected_chat {
                    let extra = format!("msg_viewers:{chat_id}:{id}");
                    let _ = self.queue.push(
                        extra.clone(),
                        Priority::Normal,
                        crate::tdlib::api::td_api::get_message_viewers(chat_id, id)
                            .with_extra(&extra),
                    );
                }
            }
            MessageAction::Author(id) => {
                if let Some(chat_id) = self.selected_chat {
                    let extra = format!("msg_author:{chat_id}:{id}");
                    let _ = self.queue.push(
                        extra.clone(),
                        Priority::Normal,
                        crate::tdlib::api::td_api::get_message_author(chat_id, id)
                            .with_extra(&extra),
                    );
                }
            }
            MessageAction::Thread(id) => self.request_open_comment_thread(id),
            MessageAction::RecognizeSpeech(id) => {
                if let Some(chat_id) = self.selected_chat {
                    // 已有识别文本：这一下只切展开 / 收起，不再重复请求识别。
                    let has_transcript = self
                        .messages
                        .iter()
                        .find(|message| message.id == id)
                        .and_then(crate::store::message::message_transcript)
                        .is_some();
                    if has_transcript {
                        crate::ui::pages::message::voice::toggle_transcript_for(ctx, id);
                    } else if let Some(reason) = super::speech::trial_block_reason(
                        self.composer_premium(),
                        &self.speech_trial,
                    ) {
                        // 免费额度用完：入口就拦下来，不发注定被拒的请求。
                        crate::ui::components::toast::warning(reason);
                    } else {
                        // 先进「识别中」：气泡立刻有可见反馈；文本随 updateMessageContent 回来。
                        crate::ui::pages::message::voice::begin_recognition(id);
                        let extra = format!("msg_speech:{chat_id}:{id}");
                        let _ = self.queue.push(
                            extra.clone(),
                            Priority::Normal,
                            crate::tdlib::api::td_api::recognize_speech(chat_id, id)
                                .with_extra(&extra),
                        );
                    }
                }
            }
            MessageAction::PollRetract(id) => {
                if let Some(chat_id) = self.selected_chat {
                    if let Err(error) = self.retract_poll_vote(chat_id, id) {
                        crate::ui::components::toast::error(error);
                    }
                } else {
                    crate::ui::components::toast::error(crate::i18n::tr_owned(
                        "own.appdata.no_active_chat_to_act_on",
                    ));
                }
            }
            MessageAction::PollStop(id) => {
                if let Some(chat_id) = self.selected_chat {
                    let _ = self.queue.push(
                        format!("poll_stop:{chat_id}:{id}"),
                        Priority::Normal,
                        crate::tdlib::api::td_api::stop_poll(chat_id, id),
                    );
                }
            }
            MessageAction::PollOptionVote { id, option_index } => {
                let Some(chat_id) = self.selected_chat else {
                    crate::ui::components::toast::error(crate::i18n::tr_owned(
                        "own.appdata.no_active_chat_to_act_on",
                    ));
                    return;
                };
                let Some(poll) = self.current_poll(id) else {
                    crate::ui::components::toast::error(crate::i18n::tr_owned(
                        "own.appdata.this_poll_option_no_longer_exists",
                    ));
                    return;
                };
                let Some(option) = poll
                    .options
                    .iter()
                    .find(|option| option.index == option_index)
                else {
                    crate::ui::components::toast::error(crate::i18n::tr_owned(
                        "own.appdata.this_poll_option_no_longer_exists",
                    ));
                    return;
                };
                if !crate::store::message::poll_can_vote(poll, id)
                    || poll.options.iter().any(|option| option.chosen)
                    || option.being_chosen
                {
                    crate::ui::components::toast::error(crate::i18n::tr_owned(
                        "own.appdata.you_can_t_vote_here_right_now",
                    ));
                    return;
                }
                if let Err(error) = self.vote_poll(chat_id, id, vec![option.index]) {
                    crate::ui::components::toast::error(error);
                }
            }
            MessageAction::PollOptionReply {
                id,
                option_id,
                text,
            } => self.composer_start_poll_option_reply(id, option_id, text),
            MessageAction::Reply(id) => self.composer_start_reply(id),
            MessageAction::Quote { id, text, position } => {
                self.composer_start_quote_reply(id, text, position)
            }
            MessageAction::Edit(id) => self.composer_start_edit(id),
            MessageAction::Select(id) => {
                if !self.p0_ui.selection.toggle(id) {
                    crate::ui::components::toast::warning(crate::i18n::tr_owned("LimitReached"));
                }
            }
            MessageAction::ClearSelection => self.p0_ui.clear_selection(),
            MessageAction::Copy(text) => super::helpers::copy_text_feedback(ctx, text),
            MessageAction::Forward(ids) => {
                self.begin_forward_selected(ids);
            }
            MessageAction::Translate(id) => {
                // 三种展示模式共用一条链路：弹窗模式在这里开弹窗，其余直接请求译文。
                self.translate_from_menu(ctx, id);
            }
            MessageAction::ShowOriginal(id) => {
                // 右键「显示原文」：移除译文 + 清请求状态，弹窗开着就一起关掉。
                crate::ui::pages::message::translation::forget(id);
                crate::ui::pages::message::translation::close_dialog(ctx);
                if let Some(chat_id) = self.selected_chat {
                    self.chat_actions.remove_translation(chat_id, id);
                }
            }
            MessageAction::CalibrateTranslation(id) => self.ai_calibrate_message(id),
            MessageAction::Report(id) => self.p0_ui.open_report(id),
            MessageAction::Pin { id, unpin } => {
                if unpin {
                    self.unpin_message(id);
                } else {
                    self.p0_ui.open_pin(id, false);
                }
            }
            MessageAction::Delete(ids) => self.request_delete_properties(ids),
            MessageAction::CopyJson { chat_id, id } => {
                // 统一走 debug_json 的请求/回包链路：@extra 与复制成功后的提示文案都按
                // 对象类型生成，不能手拼 debug_copy_json:<chat>:<id>（那样提示会变成数字串）。
                self.request_copy_json(super::debug_json::CopyJsonTarget::Message {
                    chat_id,
                    message_id: id,
                });
            }
        }
    }

    pub(crate) fn handle_profile_action(&mut self, ctx: &egui::Context, action: ProfileUiAction) {
        match action {
            // 资料页返回：栈里有上一页就弹回去，栈空才回聊天（GoBack 语义）。
            ProfileUiAction::Back => self.request_page_transition(
                crate::ui::layout::page_transition::Direction::Back,
                |app| {
                    app.back_profile();
                },
            ),
            ProfileUiAction::OpenAvatar => self.open_profile_avatar_viewer(ctx),
            ProfileUiAction::OpenChat(chat_id) => self.request_page_transition(
                crate::ui::layout::page_transition::Direction::Forward,
                move |app| {
                    app.close_profile();
                    app.route = Route::Chats;
                    app.open_chat(chat_id);
                },
            ),
            ProfileUiAction::StartChat(user_id) => self.create_private_chat(user_id),
            ProfileUiAction::ToggleMute(Some(chat_id)) => {
                if let Some(chat) = self.chat_by_id(chat_id) {
                    // 与列表右键 / 顶栏菜单 / 底栏同一档：静音用 MUTE_FOREVER（> 366 天）。
                    // -1 不满足 mute_for > 0，TDLib 会当作「未静音」，乐观状态会被回包翻回去。
                    self.set_chat_muted(
                        chat_id,
                        if chat.muted {
                            0
                        } else {
                            super::chat_list_actions::MUTE_FOREVER
                        },
                    );
                }
            }
            ProfileUiAction::Search(Some(chat_id)) => self.request_page_transition(
                crate::ui::layout::page_transition::Direction::Forward,
                move |app| {
                    app.close_profile();
                    app.route = Route::Chats;
                    app.open_chat(chat_id);
                    app.chat_actions.search.query.clear();
                },
            ),
            ProfileUiAction::More(Some(chat_id)) => {
                let _ = self.chat_by_id(chat_id).cloned();
                self.refresh_chat_for_menu(chat_id);
            }
            ProfileUiAction::Join(chat_id) => {
                // 与底栏「加入」共用同一套在途状态 / 结果处理（chatJoinResult / 错误）。
                self.membership_join(chat_id);
            }
            ProfileUiAction::Discuss(Some(chat_id)) => {
                // 资料页的「查看讨论」：频道的关联讨论组在 supergroupFullInfo 上。
                let linked = self
                    .profile_page
                    .as_ref()
                    .and_then(|data| data.supergroup_id)
                    .or_else(|| self.chats.get(chat_id).and_then(|item| item.supergroup_id))
                    .and_then(|id| self.membership.supergroup(id))
                    .map(|info| info.linked_chat_id)
                    .filter(|id| *id != 0);
                match linked {
                    Some(target) => self.open_membership_chat(target),
                    None => {
                        crate::ui::components::toast::info("此频道没有关联的讨论组");
                    }
                }
            }
            ProfileUiAction::EditChat(chat_id) => self.request_open_group_edit(chat_id),
            ProfileUiAction::Report(chat_id) => self.open_report_chat(chat_id),
            ProfileUiAction::SubmitReportChat => self.submit_report_chat(),
            ProfileUiAction::CloseReportChat => self.close_report_chat(),
            ProfileUiAction::CopyText(text) => super::helpers::copy_text_feedback(ctx, text),
            ProfileUiAction::OpenLocation {
                latitude,
                longitude,
            } => {
                // 与消息里的位置卡片共用同一条链接：微软 Bing 地图 `sp=point` 图钉
                // （只带 `cp` 只会把地图移到坐标、不画标记点）。
                let url = crate::data::maps::bing_maps_url(latitude, longitude, "");
                Self::open_external_link(ctx, &url);
            }
            ProfileUiAction::ToggleBusinessHours => {
                self.profile_hours_expanded = !self.profile_hours_expanded
            }
            ProfileUiAction::PlayProfileMusic => self.play_profile_music(),
            ProfileUiAction::OpenProfileMusicPlayer => self.open_profile_music_player(),
            // 大卡浮层里的「钱包」按钮：收起浮层后进设置里的 Gram 钱包页。
            // 资料页的缩略卡只翻 `state.wallet_open`，不再产生动作。
            ProfileUiAction::OpenWalletSettings => {
                self.request_page_transition(
                    crate::ui::layout::page_transition::Direction::Forward,
                    |app| {
                        app.close_profile();
                        app.route = Route::Settings;
                        app.settings_page = SettingsPage::Wallet;
                    },
                );
            }
            ProfileUiAction::OpenPersonalChannel(Some(chat_id)) => self.request_page_transition(
                crate::ui::layout::page_transition::Direction::Forward,
                move |app| {
                    app.close_profile();
                    app.route = Route::Chats;
                    app.open_chat(chat_id);
                },
            ),
            ProfileUiAction::OpenBotMiniApp => self.open_miniapp(),
            // 机器人「添加到群组或频道」：打开选择对话弹窗（候选由 app::bot_add 过滤）。
            ProfileUiAction::AddBotToGroup(bot_user_id) => self.open_bot_add(bot_user_id),
            // 弹窗里的两个动作：App 侧再判一次权限后发 TDLib 请求（V1 第二层）。
            ProfileUiAction::AddBotAsMember { .. } | ProfileUiAction::SaveBotAdminRights { .. } => {
                self.handle_bot_add_action(action)
            }
            // OpenStory 在 ui_shell 的 ShellAction::Profile 分支里已被截走并真的打开查看器
            // （见 app/ui_shell.rs 的 open_stories_from_profile），这里不可达；留着只会误导。
            ProfileUiAction::OpenSharedItem { tab, index } => {
                // 点击分流：音乐播放列表 / 链接外部浏览器 / 媒体·文件·语音·GIF 跳到消息。
                self.open_profile_shared_item(ctx, tab, index);
            }
            ProfileUiAction::JumpToMessage {
                chat_id,
                message_id,
            } => self.open_chat_jump_to_message(chat_id, message_id),
            ProfileUiAction::OpenUserProfile(user_id) => self.open_profile_by_user_id(user_id),
            ProfileUiAction::OpenChatProfile(chat_id) => self.open_profile_by_chat_id(chat_id),
            ProfileUiAction::LoadMore(ProfileTabKey::Members) => {
                self.request_profile_members_more()
            }
            ProfileUiAction::LoadMore(tab) => self.request_profile_media_more(tab),
            ProfileUiAction::RetryTab(tab) => self.retry_profile_tab(tab),
            ProfileUiAction::OpenDialog(dialog) => self.profile_dialog = dialog,
            ProfileUiAction::SetAutoDeleteSeconds(seconds) => self.set_profile_auto_delete(seconds),
            ProfileUiAction::LoadEmojiStatuses => self.request_profile_emoji_statuses(),
            ProfileUiAction::SearchEmojiStatuses(query) => {
                let _ = query;
            }
            ProfileUiAction::LoadMoreEmojiStatuses => self.request_profile_emoji_statuses(),
            ProfileUiAction::SetEmojiStatus(id) => self.set_profile_emoji_status(id),
            // 跨平台：egui 0.37 的 Context::open_url（egui-winit / eframe 负责系统打开）。
            ProfileUiAction::SelectGiftCollection(collection_id) => {
                self.select_profile_gift_collection(collection_id)
            }
            ProfileUiAction::OpenLink(target) => self.open_link(ctx, &target),
            ProfileUiAction::OpenExternal(url) => Self::open_external_link(ctx, &url),
            ProfileUiAction::StartSecretChat(user_id) => self.start_profile_secret_chat(user_id),
            ProfileUiAction::ToggleProtectedContent(value) => {
                self.toggle_profile_protected_content(value)
            }
            ProfileUiAction::ToggleBlock { user_id, blocked } => {
                self.toggle_profile_block(user_id, blocked)
            }
            ProfileUiAction::SaveContact {
                user_id,
                first_name,
                last_name,
            } => self.save_profile_contact(user_id, &first_name, &last_name),
            ProfileUiAction::DeleteContact(user_id) => self.delete_profile_contact(user_id),
            ProfileUiAction::CopyJson(kind) => self.copy_profile_json(kind),
            ProfileUiAction::Call(_chat_id) => {
                // 通话（VoIP）需要 tgcalls 级媒体层，本客户端没有实现；V2 要求「做不了就不假装
                // 做」——所以只给一句明确的中文原因，不先跳进私聊制造「正在呼叫」的错觉。
                crate::ui::components::toast::info(crate::i18n::tr_owned(
                    "own.legacy.calls_aren_t_supported_yet_voice_and_video_calls_aren_t_implemen",
                ));
            }
            _ => {}
        }
    }

    /// 跨平台打开外部链接：egui 0.37 自带 `Context::open_url`（egui-winit / eframe 负责系统打开）。
    /// `openSharedLink` 只放行 http(s)。
    pub(crate) fn open_external_link(ctx: &egui::Context, url: &str) {
        let url = url.trim();
        // 资料页简介 / 消息实体的邮箱、电话号码也用系统默认应用打开。
        let allowed = (url.starts_with("https://")
            || url.starts_with("http://")
            || url.starts_with("mailto:")
            || url.starts_with("tel:"))
            && !url.chars().any(char::is_control);
        if !allowed {
            crate::ui::components::toast::warning(crate::i18n::tr_owned(
                "own.appdata.only_http_https_links_can_be_opened",
            ));
            return;
        }
        ctx.open_url(egui::OpenUrl::new_tab(url));
    }

    pub(crate) fn note_music_file_ready(&mut self, file_id: i32, path: &std::path::Path) {
        if let Some(player) = self.music_player.as_mut() {
            player.on_file_downloaded(file_id, path);
            // 封面高清图下载完成后刷新路径，模糊背景 cache key 随之升级。
            for track in &mut player.playlist {
                if let Some(cover) = track.cover.as_mut() {
                    if cover.file_id == file_id && cover.local_path.is_none() {
                        cover.local_path = Some(path.to_path_buf());
                    }
                }
            }
        }
    }

    pub(crate) fn open_composer_emoji(&mut self, anchor: Rect) {
        self.request_emoji_picker();
        self.emoji_media_open();
        let mut state = crate::ui::overlays::emoji_picker::PickerState::new(
            crate::ui::overlays::emoji_picker::Host::Composer,
        )
        .with_anchor(anchor);
        state.set_recent(self.settings.emoji.recent.iter().cloned());
        state.set_custom_groups(self.emoji_picker_groups());
        self.emoji_picker = Some(state);
    }
}

fn schedule_value(request: ScheduleRequest) -> Value {
    use crate::tdlib::api::td_api as td;
    let state = match request {
        ScheduleRequest::SendWhenOnline { .. } => {
            td::MessageSchedulingState::messageSchedulingStateSendWhenOnline
        }
        ScheduleRequest::SendAt { unix_time, .. } => {
            td::MessageSchedulingState::messageSchedulingStateSendAtDate {
                send_date: i32::try_from(unix_time).unwrap_or(0),
                repeat_period: 0,
            }
        }
    };
    serde_json::to_value(state).unwrap_or(Value::Null)
}
