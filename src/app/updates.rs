//! TDLib update dispatch into application state.

use super::*;

use crate::tdlib::api::td_api as td;

/// `loadChats` 连续多少页没有新会话就判定到底（保险丝，不是页数上限）。

/// TD_TRACE 是否开启（只读一次环境变量）。
///
/// `handle_update` 每条 update 都要判断一次；`std::env::var_os` 每次都要做环境变量
/// 查找（Windows 上还带锁），同步期每帧几千条 update 时这是纯浪费。
fn trace_enabled() -> bool {
    static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TRACE.get_or_init(|| std::env::var_os("TD_TRACE").is_some())
}

// ---- 入站 JSON 实现（入站使用 JSON 实现，不做 typed 反序列化） ----

/// JSON 实现：按 state.@type 映射连接状态。
fn connection_state_from_json_legacy(update: &Value) -> ConnectionState {
    let state = update
        .get("state")
        .and_then(|s| s.get("@type"))
        .and_then(Value::as_str)
        .unwrap_or("connectionStateNone");
    match state {
        "connectionStateReady" => ConnectionState::Ready,
        "connectionStateConnecting" => ConnectionState::Connecting,
        "connectionStateConnectingToProxy" => ConnectionState::ConnectingToProxy,
        "connectionStateUpdating" => ConnectionState::Updating,
        "connectionStateWaitingForNetwork" => ConnectionState::WaitingForNetwork,
        _ => ConnectionState::Connecting,
    }
}

/// 入站只走 JSON 实现。
fn connection_state_from_json(update: &Value) -> ConnectionState {
    connection_state_from_json_legacy(update)
}

/// JSON 兼容路径：字段缺失时给空串（与迁移前一致）。
fn recovery_email_pattern_from_json_legacy(update: &Value) -> String {
    update
        .get("email_address_pattern")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// 入站只走 JSON 实现。
fn recovery_email_pattern_from_json(update: &Value) -> String {
    recovery_email_pattern_from_json_legacy(update)
}

/// JSON 兼容路径：直接读 value 字段。
fn option_string_value_from_json_legacy(update: &Value) -> Option<String> {
    update
        .get("value")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// 入站只走 JSON 实现。
fn option_string_value_from_json(update: &Value) -> Option<String> {
    option_string_value_from_json_legacy(update)
}

/// JSON 兼容路径：name == version 时读 /value/value。
fn version_option_from_json_legacy(update: &Value) -> Option<String> {
    if update.get("name").and_then(Value::as_str) == Some("version") {
        return update
            .pointer("/value/value")
            .and_then(Value::as_str)
            .map(str::to_owned);
    }
    None
}

/// 入站只走 JSON 实现。
fn version_option_from_json(update: &Value) -> Option<String> {
    version_option_from_json_legacy(update)
}

/// JSON 兼容路径：pointer("/star_amount/star_count")。
fn star_balance_from_json_legacy(update: &Value) -> Option<i64> {
    crate::store::models::int_at(update, "/star_amount/star_count")
}

/// 入站只走 JSON 实现。
fn star_balance_from_json(update: &Value) -> Option<i64> {
    star_balance_from_json_legacy(update)
}

/// JSON 兼容路径：读 gram_amount。
fn gram_amount_from_json_legacy(update: &Value) -> Option<i64> {
    update
        .get("gram_amount")
        .and_then(crate::store::models::int_of)
}

/// 入站只走 JSON 实现。
fn gram_amount_from_json(update: &Value) -> Option<i64> {
    gram_amount_from_json_legacy(update)
}

/// JSON 兼容路径：同时接受数字与字符串形式的 custom emoji id。
fn emoji_status_custom_ids_from_json_legacy(update: &Value) -> Vec<i64> {
    update
        .get("custom_emoji_ids")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|id| {
            id.as_i64()
                .or_else(|| id.as_str().and_then(|value| value.parse::<i64>().ok()))
        })
        .filter(|id| *id > 0)
        .collect()
}

/// 入站只走 JSON 实现。
fn emoji_status_custom_ids_from_json(update: &Value) -> Vec<i64> {
    emoji_status_custom_ids_from_json_legacy(update)
}

/// JSON 实现：filter_map(int_of)。
fn contact_ids_from_json_legacy(update: &Value) -> Vec<i64> {
    update
        .get("user_ids")
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(crate::store::models::int_of)
                .collect()
        })
        .unwrap_or_default()
}

/// 入站只走 JSON 实现。
fn contact_ids_from_json(update: &Value) -> Vec<i64> {
    contact_ids_from_json_legacy(update)
}

/// JSON 实现：只在 chat_ids 数组存在时返回。
fn chat_order_ids_from_json_legacy(update: &Value) -> Option<Vec<i64>> {
    update.get("chat_ids").and_then(Value::as_array).map(|ids| {
        ids.iter()
            .filter_map(crate::store::models::int_of)
            .collect()
    })
}

/// 入站只走 JSON 实现。
fn chat_order_ids_from_json(update: &Value) -> Option<Vec<i64>> {
    update.get("chat_ids").and_then(Value::as_array)?;
    chat_order_ids_from_json_legacy(update)
}

/// JSON 兼容路径：pointer("/count")，缺失/非数字按 0。
fn count_response_from_json_legacy(update: &Value) -> i32 {
    update
        .pointer("/count")
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32
}

/// 入站只走 JSON 实现。
fn count_response_from_json(update: &Value) -> i32 {
    count_response_from_json_legacy(update)
}

/// updateDeleteMessages 的 JSON 解析结果。
struct DeletedMessages {
    chat_id: Option<i64>,
    from_cache: bool,
    message_ids: Option<Vec<i64>>,
}

/// JSON 实现：字段缺失保持「无」语义。
fn deleted_messages_from_json_legacy(update: &Value) -> DeletedMessages {
    DeletedMessages {
        chat_id: update.get("chat_id").and_then(crate::store::models::int_of),
        from_cache: update
            .get("from_cache")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        message_ids: update
            .get("message_ids")
            .and_then(Value::as_array)
            .map(|ids| {
                ids.iter()
                    .filter_map(crate::store::models::int_of)
                    .collect()
            }),
    }
}

/// 入站只走 JSON 实现。
fn deleted_messages_from_json(update: &Value) -> DeletedMessages {
    deleted_messages_from_json_legacy(update)
}

/// updateMessageSendFailed 的 JSON 解析结果。
struct MessageSendFailure {
    chat_id: Option<i64>,
    old_message_id: Option<i64>,
    error_message: Option<String>,
}

/// JSON 实现：pointer 读 message.chat_id / error.message。
fn message_send_failure_from_json_legacy(update: &Value) -> MessageSendFailure {
    MessageSendFailure {
        chat_id: update
            .pointer("/message/chat_id")
            .and_then(crate::store::models::int_of),
        old_message_id: update
            .get("old_message_id")
            .and_then(crate::store::models::int_of),
        error_message: update
            .pointer("/error/message")
            .and_then(Value::as_str)
            .map(str::to_owned),
    }
}

/// 入站只走 JSON 实现。
fn message_send_failure_from_json(update: &Value) -> MessageSendFailure {
    message_send_failure_from_json_legacy(update)
}

/// JSON 实现：pointer("/id")。
fn chat_id_from_json_legacy(update: &Value) -> Option<i64> {
    crate::store::models::int_at(update, "/id")
}

/// 入站只走 JSON 实现。
fn chat_id_from_json(update: &Value) -> Option<i64> {
    chat_id_from_json_legacy(update)
}

impl App {
    /// 把 `secretChat` 对象的加密状态落进 ChatStore（按 secret chat id 对号）。
    ///
    /// 两个来源共用：`getSecretChat` 回包（资料页密钥卡 + 底栏状态）与
    /// `updateSecretChat` 推送。失败不能静默（V3）：id 缺失 / 非法时打日志 ——
    /// 否则底栏会永远停在旧状态，界面上没有任何线索。
    fn apply_secret_chat_state(&mut self, secret: &Value) {
        let Some(secret_chat_id) = secret.get("id").and_then(Value::as_i64) else {
            eprintln!("[tdlib] secretChat 缺少 id，底栏加密状态未更新");
            return;
        };
        let Ok(secret_chat_id) = i32::try_from(secret_chat_id) else {
            eprintln!("[tdlib] secretChat id 超出 i32（{secret_chat_id}），底栏加密状态未更新");
            return;
        };
        self.chats.apply_secret_chat(
            secret_chat_id,
            crate::store::models::SecretChatInfo::from_json(secret),
        );
    }

    /// `userFullInfo` 的跨页字段 → users 表（聊天页、资料页共用）。
    ///
    /// 这个位只存在于 userFullInfo（`user` 对象上没有），而「为此聊天设置了新壁纸」
    /// 卡片按钮的判定（`store::chat_background::WallpaperButton::resolve`）读的是
    /// users 表里的快照。陌生人账号信息卡的「非官方账号」还要读 `bot_verification`
    /// （注意不是蓝 V `verification_status`）：它在 `userFullInfo` 上，也必须落缓存。
    /// 缺字段时**不动**已有值，避免兼容版本 / 部分封装的回包把已知权限覆盖成默认值。
    fn apply_user_full_permissions(&mut self, user_id: Option<i64>, full: &Value) {
        let Some(user_id) = user_id else {
            return;
        };
        let Some(user) = self.users.get_mut(&user_id) else {
            // 用户还没进表（full info 先于 getUser 到达）：留一条占位，后续
            // `updateUser` 插入时会用 `from_json` 的默认值覆盖——但那时我们也会再收到
            // updateUserFullInfo，不会长期停在错的位上。
            return;
        };
        if let Some(allows) = full.get("set_chat_background").and_then(Value::as_bool) {
            user.set_chat_background = allows;
        }
        if let Some(verification) = full.get("bot_verification") {
            user.bot_verification =
                crate::store::models::BotVerificationView::from_json(Some(verification));
        }
        if let Some(count) = full.get("group_in_common_count").and_then(Value::as_i64) {
            user.group_in_common_count = count.clamp(0, i64::from(i32::MAX)) as i32;
        }
    }

    /// 服务消息「某人已为所有聊天设置自毁计时器」里的 `from_user_id` 名字，可能在
    /// 消息解析之后才由 `updateUser` / `getUser` 到达；收到 user 更新后刷新当前
    /// 会话与评论线程中已有计时器服务消息的 `member_names`。
    fn refresh_autodelete_member_names(&mut self) {
        fn refresh(
            message: &mut crate::store::message::MessageView,
            users: &HashMap<i64, crate::store::models::UserInfo>,
        ) {
            let crate::store::message::MessageContent::Service(service) = &mut message.content
            else {
                return;
            };
            if service.kind != "messageChatSetMessageAutoDeleteTime" {
                return;
            }
            let from_user_id = service
                .data
                .get("from_user_id")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            if from_user_id == 0 {
                return;
            }
            let Some(name) = users
                .get(&from_user_id)
                .map(|user| user.display())
                .filter(|name| !name.trim().is_empty())
            else {
                return;
            };
            if service.member_names.first().map(String::as_str) != Some(name.as_str()) {
                service.member_names = vec![name];
            }
        }

        let users = &self.users;
        for message in &mut self.messages {
            refresh(message, users);
        }
        if let Some(thread) = self.thread.as_mut() {
            refresh(&mut thread.root, users);
            for comment in &mut thread.comments {
                refresh(comment, users);
            }
        }
    }

    pub(super) fn handle_update(&mut self, update: Value) {
        crate::tdlib::file_stream::observe(&update);
        let kind = update
            .get("@type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let extra = update
            .get("@extra")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        #[cfg(debug_assertions)]
        if self.settings.net_extra.dev_log_updates && kind.starts_with("update") {
            let raw = update.to_string();
            let preview = raw.chars().take(180).collect();
            self.settings.net_extra.dev_updates.insert(
                0,
                crate::settings::net::DevUpdate {
                    kind: kind.clone(),
                    time: crate::data::text::chat_time_text(unix_now()),
                    preview,
                    raw,
                },
            );
            self.settings.net_extra.dev_updates.truncate(200);
        }

        if !extra.is_empty() {
            // 任何带 @extra 的回复（含错误）都解除请求去重，否则同一 key 永远不再发
            self.queue.done(&extra);
        }
        if trace_enabled() {
            eprintln!("[update] {kind} extra={extra}");
        }
        if std::env::var_os("TD_TRACE_RAW").is_some() {
            let raw = update.to_string();
            if raw.len() < 400_000 {
                eprintln!("[raw] {raw}");
            }
        }

        // AI 运行时宿主请求的 TDLib 回包（@extra = aihost:<id>）。
        if extra.starts_with("aihost:") {
            self.ai_on_tdlib_response(&extra, &update);
            return;
        }
        // 设置页「总结 / 压缩」的历史读取回包。
        if extra.starts_with("aihist:") {
            self.ai_on_history_response(&extra, &update);
            return;
        }

        if self.note_sticker_outline(&extra, &update) {
            return;
        }

        if self.handle_member_tags_response(&kind, &extra, &update) {
            return;
        }

        // 内部链接跳转：getInternalLinkType / 消息链接 / 邀请 / 用户查找的分步回包。
        if extra.starts_with("link:") {
            self.handle_link_response(&extra, &update);
            return;
        }

        // Mini App：getMainWebApp 等回包 + updateWebAppMessageSent 由 miniapp_app 统一路由。
        if self.miniapp_handle_update(&update) {
            return;
        }

        // 频道评论线程：getMessageThread / getMessageThreadHistory / sendMessage 回包。
        if self.handle_thread_update(&kind, &extra, &update) {
            return;
        }
        // 顶部全局搜索：searchChats / searchChatsOnServer / searchMessages / getChat 回包。
        if extra.starts_with("gsearch_") {
            self.handle_global_search(&extra, &update);
            return;
        }
        if kind == "updateMessageInteractionInfo" {
            self.handle_message_interaction_info(&update);
        }

        if kind == "error" {
            // 会话举报（reportChat 选项流）失败：弹窗留着可重试，状态里记原因（V3）。
            if extra.starts_with("report_chat:") {
                let message = update
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let code = update.get("code").and_then(Value::as_i64).unwrap_or(0);
                self.handle_report_chat_error(&message, code as i32);
                return;
            }
            if let Some(chat_id) = extra
                .strip_prefix("chat_senders:")
                .and_then(|rest| rest.parse::<i64>().ok())
            {
                // 拉可用身份失败：不打扰用户，界面表现为没有选择器，下次再试。
                eprintln!("[tdlib] 发送身份列表请求失败 {chat_id}: {extra}");
                self.fail_chat_senders(chat_id);
                return;
            }
            if extra.starts_with("chat_sender_set:") {
                let message = update
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                self.fail_set_chat_sender(&message);
                return;
            }
            if extra.starts_with("p0_translate_auto:") {
                self.ai_auto_translate_failed(&extra);
                return;
            }
            // 语音转文字：recognizeSpeech 只回 Ok，文本随 updateMessageContent 回来；
            // 这里的错误回包要收起「识别中」并提示，不能落进通用「操作失败」。
            if let Some(rest) = extra.strip_prefix("msg_speech:") {
                if let Some(message_id) =
                    rest.split(':').nth(1).and_then(|id| id.parse::<i64>().ok())
                {
                    self.fail_speech_recognition(message_id, &update);
                }
                return;
            }
            if extra.starts_with("gsearch_") {
                self.fail_global_search(&extra);
                return;
            }
            if extra.starts_with("custom_emoji_batch:") {
                self.note_custom_emoji_error(&extra, self.clock);
                return;
            }
            if let Some(key) = extra.strip_prefix("map_thumb:") {
                // 地图缩略图请求失败（比如 location 非法 / 该 zoom 无可视图）：
                // 放开去重让下一轮重试，界面继续显示占位底色。
                self.on_map_thumbnail_error(key);
                return;
            }
            if extra.starts_with("downloadFile:") {
                self.queue.fail_download(&extra, self.clock);
                return;
            }
            if extra.starts_with("emoji_search:")
                || extra.starts_with("emoji_custom_search:")
                || extra.starts_with("emoji_installed_sets:")
                || extra.starts_with("emoji_trending_sets:")
                || extra.starts_with("emoji_set:")
            {
                self.note_emoji_search_error(&extra);
                return;
            }
            if extra.starts_with("emoji_media_") {
                let message = update
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                self.note_emoji_media_error(&extra, message);
                return;
            }
            if matches!(
                extra.as_str(),
                "emoji_status_recent" | "emoji_status_choices" | "emoji_status_themed"
            ) {
                self.emoji_status_choices_requested = false;
                return;
            }
            let code = update.get("code").and_then(Value::as_i64).unwrap_or(0);
            let message = update
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            // 摘要失败：错误落在消息的摘要头上（点一下重试），不弹全局 toast，
            // 也不能落到下面的通用 p0_ 分支被当成「操作失败」。
            if extra.starts_with("p0_summarize:") {
                self.on_summary_error(&extra, &message);
                return;
            }
            // 底栏「加入」：审核群回 INVITE_REQUEST_SENT 是「申请已提交」而不是失败。
            if let Some(chat_id) = extra
                .strip_prefix("join_chat:")
                .and_then(|rest| rest.parse::<i64>().ok())
            {
                self.handle_join_error(chat_id, &message);
                return;
            }
            // 成员信息按需拉取失败：保持「输入框」原状，下次打开会话再试，不打扰用户。
            if extra.starts_with("membership_") {
                eprintln!("[tdlib] 成员信息请求失败 {code} ({extra}): {message}");
                return;
            }
            // 群 / 频道编辑页的动作 / 只读请求失败：清加载态、按动作 toast，不吞错。
            if extra.starts_with("group_edit:") {
                self.handle_group_edit_response_error(&extra, &message);
                return;
            }
            // 社区请求失败：清在飞标记 / 保存态，按动作 toast（见 app/community.rs）。
            if extra.starts_with("community:") {
                self.handle_community_error(&extra, &message);
                return;
            }
            // 贴纸包详情：加载 / 安装切换 / 获取链接 / 分享失败（见 app/sticker_set.rs）。
            if extra.starts_with("sticker_dialog_") {
                self.handle_sticker_set_error(&extra, &message);
                return;
            }
            // 故事播放器动作失败（复制链接 / 回复 / 反应 / 分享 / 观看者）：
            // 回滚乐观反应、清加载态，再按动作 toast（见 app/stories.rs）。
            if extra.starts_with("story_link:")
                || extra.starts_with("story_reply:")
                || extra.starts_with("story_reaction:")
                || extra.starts_with("story_share:")
                || extra.starts_with("story_viewers:")
            {
                self.handle_story_extra_error(&extra, code, &message);
                return;
            }
            if extra.starts_with("settings:") {
                self.handle_settings_error(&extra, &message, code);
                return;
            }
            if extra.starts_with("debug_copy_json:") {
                crate::ui::components::toast::error(format!("复制原始 JSON 失败：{message}"));
                return;
            }
            if extra.starts_with("music_queue:") {
                // 队列补齐失败不打断当前播放，保留已加载的队列。
                self.music_queue_request = None;
                return;
            }
            if extra.starts_with("profile_audio_add:") || extra.starts_with("profile_audio_remove:")
            {
                crate::ui::components::toast::error(message);
                return;
            }
            if let Some(id) = extra
                .strip_prefix("profile_groups_in_common:")
                .and_then(|rest| rest.parse::<i64>().ok())
            {
                // 共同群组失败：不能静默（否则标签区永远停在「暂无共同群组」）。
                eprintln!("[tdlib] 共同群组请求失败 ({extra}): {message}");
                if self
                    .profile_page
                    .as_ref()
                    .map(|data| data.id == id)
                    .unwrap_or(false)
                {
                    self.note_profile_common_groups_failed();
                }
                return;
            }
            if extra.starts_with("profile_gifts:") || extra.starts_with("profile_gift_collections:")
            {
                // 礼物拉取失败：清 loading 并标记已尝试，避免资料页每帧重发；
                // 重新打开资料页会重建 ProfileData（strip_demo_profile 重置），届时再重试。
                if let Some(data) = self.profile_page.as_mut() {
                    data.gifts_loading = false;
                    data.gifts_loaded = true;
                }
                eprintln!("[tdlib] 资料页礼物请求失败 ({extra}): {message}");
                return;
            }
            if extra.starts_with("profile_secret_chat:") {
                // getSecretChat 失败（会话已关闭 / 已删除 / 无权限）：V3 要求有可见结果，
                // 不能静默——否则加密密钥卡停在「暂时无法获取加密密钥」且毫无反馈。
                eprintln!("[tdlib] getSecretChat 失败 {code} ({extra}): {message}");
                if self
                    .profile_page
                    .as_ref()
                    .map(|data| data.kind == ProfileKind::Secret)
                    .unwrap_or(false)
                {
                    crate::ui::components::toast::error(format!("无法获取加密密钥：{message}"));
                }
                return;
            }
            if extra.starts_with("count:") || extra.starts_with("profile_media:") {
                // 资料页共享媒体失败不打扰用户：计数 6 路并发，串行 toast 只会刷屏。
                // 失败也要收敛在飞数量 / 加载行，否则标签栏为空时页面会一直转圈。
                eprintln!("[tdlib] 资料页请求失败 {code} ({extra}): {message}");
                if let Some(chat_id) = extra
                    .strip_prefix("count:")
                    .and_then(|rest| rest.split(':').next())
                    .and_then(|id| id.parse::<i64>().ok())
                {
                    if self.profile_matches_chat(chat_id) {
                        if let Some(data) = self.profile_page.as_mut() {
                            profile_store::note_count_failed(data);
                        }
                    }
                    return;
                }
                if let Some(rest) = extra.strip_prefix("profile_media:") {
                    let mut parts = rest.splitn(3, ':');
                    let chat_id = parts.next().and_then(|id| id.parse::<i64>().ok());
                    let tab = parts
                        .next()
                        .and_then(|name| ProfileTabKey::from_key(&name.to_ascii_lowercase()));
                    if let (Some(chat_id), Some(tab)) = (chat_id, tab) {
                        self.note_profile_media_failed(chat_id, tab);
                    }
                }
                return;
            }
            if extra.starts_with("set_emoji_status:") {
                self.note_emoji_status_error(&extra, &message);
                return;
            }
            if let Some(pack_id) = extra.strip_prefix("lang_pack:") {
                let pack_id = pack_id.to_owned();
                self.lang_pack_pending = None;
                crate::ui::components::toast::error(format!(
                    "下载语言包 {pack_id} 失败：{message}"
                ));
                return;
            }
            if extra.starts_with("lang_sync:") || extra == "lang_target" || extra == "lang_pack_id"
            {
                // setOption / synchronizeLanguagePack 失败不打断切换：本地字符串仍可读
                eprintln!("[i18n] {extra} 失败: {message}");
                return;
            }
            if extra == "lang_packs" {
                // 离线 / TDLib 未初始化：保留本地缓存列表
                eprintln!("[i18n] getLocalizationTargetInfo 失败: {message}");
                return;
            }
            // 文件夹分页：404 = 该列表到底（ChatListService 收到 404 置 HaveFullList）
            // 其它错误按一次空页计，不把列表判死，下次滚动还能再试。
            if let Some(rest) = extra.strip_prefix("load_folder:") {
                if let Ok(folder_id) = rest.parse::<i32>() {
                    let paging = self.folder_paging.entry(folder_id).or_default();
                    if code == 404 {
                        paging.exhausted = true;
                        paging.empty_pages = 0;
                    } else {
                        paging.empty_pages = paging.empty_pages.saturating_add(1);
                    }
                }
                return;
            }
            // loadActiveStories 在动态列表加载完时固定返回 404，不是错误（一致）。
            if extra == "story_list_main" || extra == "story_list_archive" {
                if code != 404 {
                    eprintln!("[tdlib] 动态列表加载失败 {code} ({extra}): {message}");
                }
                return;
            }
            // getStory 失败（已过期 / 无权限）：圆环保留，播放器退回占位，不打扰用户。
            if extra.starts_with("story_full:") {
                eprintln!("[tdlib] getStory 失败 {code} ({extra}): {message}");
                return;
            }
            // getChatActiveStories 失败（无动态 / 无权限）：圆环本来就不该出现。
            if extra.starts_with("story_active:") || extra == "story_self_chat" {
                return;
            }
            // loadChats 在列表到底时固定返回 404，不是错误（到底即停）
            if extra == "load_chats" || extra == "load_archived" {
                // 无论到底还是出错，首屏加载态都该收起来了：继续转圈只会骗用户。
                if extra == "load_chats" {
                    self.chat_list_loading = false;
                }
                if code == 404 {
                    if extra == "load_chats" {
                        self.chat_list_exhausted = true;
                    } else {
                        self.archive_exhausted = true;
                    }
                    // 到底说明本批会话已经全在本地：用有序 id 校准一次列表顺序
                    self.request_chat_order(extra == "load_archived");
                    return;
                }
                // 其它错误（网络 / 限流）：留在队列里由超时回收，下次滚动还能再试
                return;
            }
            if extra.starts_with("pinned_") {
                // 置顶可能因权限 / 会话不可搜索而失败：静默收敛 Loading，不打扰用户。
                self.fail_pinned_request(&extra);
                return;
            }
            if let Some(rest) = extra.strip_prefix("topics_list:") {
                // 话题列表拉取失败（论坛无权限 / 私信群 404 到底 / 网络错误）：收敛 Loading。
                if let Some((chat_id, generation)) = rest.split_once(':') {
                    if let (Ok(chat_id), Ok(generation)) =
                        (chat_id.parse::<i64>(), generation.parse::<u64>())
                    {
                        self.on_topic_list_error(chat_id, generation, code);
                    }
                }
                return;
            }
            if extra.starts_with("topic_info:") {
                // 单个话题拉取失败（已删除 / 无权限）：话题列表里保留旧行即可。
                return;
            }
            if message.contains("WALLET_UNAVAILABLE") {
                self.server.wallet.unavailable = true;
            }
            if extra.starts_with("slice_jump:") {
                // 置底 / 未读边界切片失败：收敛等待状态并给可见反馈（V3）。
                if let Some((chat_id, generation, kind, attempt)) = parse_slice_jump_extra(&extra) {
                    let matches = self.selected_chat == Some(chat_id)
                        && generation == self.history.generation
                        && self
                            .history
                            .slice_jump
                            .is_some_and(|jump| jump.kind == kind && jump.attempt_id == attempt);
                    if matches {
                        self.history.slice_jump = None;
                        if kind == SliceJumpKind::Unread {
                            self.message_detail.pending_unread = false;
                            self.message_detail.jump_target_since = None;
                        }
                        eprintln!(
                            "[jump] slice jump failed kind={kind:?} chat={chat_id} code={code}: {message}"
                        );
                        crate::ui::components::toast::error(crate::i18n::tr_own(
                            "加载失败，请重试",
                        ));
                    }
                }
                return;
            }
            if extra.starts_with("reply_slice:") {
                // 引用跳转补页失败（目标已删除 / 无权限）：清掉等待目标，允许再次跳转并报错。
                if let Some((chat_id, generation, target)) = parse_reply_slice_extra(&extra) {
                    if self.selected_chat == Some(chat_id) && generation == self.history.generation
                    {
                        self.requested_slices.remove(&(chat_id, target));
                        if self.message_detail.jump_state.target == Some(target) {
                            self.message_detail.jump_state.cancel();
                            self.message_detail.jump_target_since = None;
                            eprintln!(
                                "[jump] reply slice failed target={target} code={code}: {message}"
                            );
                            crate::ui::components::toast::error(crate::i18n::tr_own(
                                "无法定位该消息，可能已被删除",
                            ));
                        }
                    }
                }
                return;
            }
            if let Some(rest) = extra.strip_prefix("reply_preview:") {
                // `getRepliedMessage` 失败时退回按目标 id 拉一段历史；目标进消息表后
                // `resolve_message_meta` 会从快照补上引用块，不需要用户切频道重进。
                let parts: Vec<&str> = rest.split(':').collect();
                let chat_id = parts.first().and_then(|id| id.parse::<i64>().ok());
                let target_id = parts.get(1).and_then(|id| id.parse::<i64>().ok());
                if self.selected_chat == chat_id {
                    if let Some(target_id) = target_id {
                        self.load_message_slice(target_id);
                    }
                }
                return;
            }
            if extra.starts_with("rich_full:") {
                crate::ui::components::toast::error(format!("加载完整富消息失败：{message}"));
                return;
            }
            // 清单勾选回包（`p0_checklist:{chat_id}:{message_id}:{task_id}`）。
            if let Some(rest) = extra.strip_prefix("p0_checklist:") {
                // TODO_NOT_MODIFIED：目标状态已被其它端写入，与本次意图一致，按成功处理。
                if message.contains("TODO_NOT_MODIFIED") {
                    return;
                }
                if message.contains("PREMIUM_ACCOUNT_REQUIRED") {
                    crate::ui::components::toast::warning(
                        crate::i18n::tr(
                            "TodoPremiumRequired",
                            "Only Telegram Premium subscribers can mark tasks as done.",
                        )
                        .replace("**", ""),
                    );
                } else {
                    crate::ui::components::toast::error(format!("勾选任务失败：{message}"));
                }
                // 乐观更新与服务端不一致：重新拉一次清单消息，以服务端为准。
                let mut parts = rest.split(':');
                let chat_id = parts.next().and_then(|id| id.parse::<i64>().ok());
                let message_id = parts.next().and_then(|id| id.parse::<i64>().ok());
                if let (Some(chat_id), Some(message_id)) = (chat_id, message_id) {
                    let _ = self.queue.push(
                        format!("p0_checklist_refresh:{chat_id}:{message_id}"),
                        Priority::Normal,
                        crate::tdlib::api::td_api::get_message(chat_id, message_id),
                    );
                }
                return;
            }
            eprintln!("[tdlib] error {code} ({extra}): {update}");
            // 删除前的属性查询失败：仍按「该条不可 revoke」收集，避免弹窗永远不出现。
            if extra.starts_with("delete_props:") {
                self.on_delete_properties_response(&extra, &update);
                return;
            }
            if extra == "send_message"
                || extra.starts_with("p0_")
                || extra.starts_with("chat_menu:")
            {
                crate::ui::components::toast::error(format!("操作失败：{message}"));
                return;
            }
            if extra.starts_with("chat_history") {
                // 当前会话的历史拉取失败：停止转圈、展示空态，并用 toast 提示
                if parse_history_extra(&extra)
                    .map(|(id, generation, _, _)| {
                        self.selected_chat == Some(id) && generation == self.history.generation
                    })
                    .unwrap_or(true)
                {
                    self.messages_loaded = true;
                    // 失败后不再补发，避免 TDLib 报错时后台每 300ms 打一条请求；
                    // 用户下次滚到顶部会重新发起。
                    self.history.pending = false;
                    self.history.attempts = 0;
                }
                crate::ui::components::toast::error(format!("加载消息失败：{message}"));
                return;
            }
            if extra == "auth_qr" {
                // 二维码请求是「后台推进」型：上一笔还在处理时 TDLib 会回
                // ANOTHER_AUTHORIZATION_QUERY（也只 console.warn），不是错误。
                // 其它失败交给 5s 退避重试，界面保持「正在获取二维码」等待态。
                let another = message.to_uppercase().contains("ANOTHER_AUTHORIZATION");
                eprintln!(
                    "[tdlib] auth_qr 失败（{}）: {message}",
                    if another { "排队中" } else { "退避重试" }
                );
                self.auth.note_qr_error(&message);
                return;
            }
            if extra.starts_with("auth_") {
                // 登录流程请求失败：解锁按钮、按 规则映射文案并 toast
                let mut text = self.auth.on_request_error(&message);
                if message.contains("API_ID_INVALID") {
                    text = "API 凭据无效：请在登录设置 → API 填写有效 ID/Hash".to_owned();
                }
                crate::ui::components::toast::error(text);
                if extra == "auth_code" || extra == "auth_password" {
                    self.auth.shake();
                }
                // 恢复码错误：清空输入，方便重新输入。
                if extra == "auth_password_recover"
                    && (message.contains("RECOVERY_CODE_INVALID")
                        || message.contains("CODE_INVALID"))
                {
                    self.auth.recovery_code.clear();
                }
                // 验证码过期 / 手机号无效：拉一次当前授权态，让页面回到正确步骤
                if message.contains("PHONE_CODE_EXPIRED")
                    || message.contains("PHONE_NUMBER_INVALID")
                {
                    self.send(td::get_authorization_state().with_extra("auth_state"));
                }
            }
            // 其它后台请求（getMe / getContacts / getUser）只记日志，不打断用户
            return;
        }

        // 调试「复制原始 JSON」：TDLib 回复原样交给剪贴板（Root 下一帧写入）。
        if let Some(caption) = extra.strip_prefix("debug_copy_json:") {
            self.note_copy_json_reply(caption, &update);
            return;
        }

        if kind == "chat" {
            if let Some(chat_id) = extra
                .strip_prefix("chat_menu:refresh:")
                .and_then(|id| id.parse::<i64>().ok())
            {
                if let Some(mut item) = crate::store::models::chat_from_json(&update) {
                    if item.id != chat_id {
                        return;
                    }
                    if let Some(existing) = self.chats.get(chat_id).cloned() {
                        item.kind = existing.kind;
                        item.deleted = existing.deleted;
                        item.online = existing.online;
                        item.status_text = existing.status_text;
                        item.is_public = existing.is_public.or(item.is_public);
                    }
                    if let Some(supergroup_id) = item.supergroup_id {
                        let _ = self.queue.push(
                            format!("chat_menu:supergroup:{supergroup_id}"),
                            Priority::High,
                            td::get_supergroup(supergroup_id),
                        );
                    }
                    self.chats.insert(item);
                    self.refresh_personal_chat_candidate(chat_id);
                }
                return;
            }
            if let Some(pending) = extra.strip_prefix("chat_menu:mute_fetch:") {
                if let Some((chat_id, mute_for)) = pending.rsplit_once(':') {
                    if let (Ok(chat_id), Ok(mute_for)) =
                        (chat_id.parse::<i64>(), mute_for.parse::<i32>())
                    {
                        let Some(current) = update.pointer("/notification_settings").cloned()
                        else {
                            return;
                        };
                        // 通知设置对象来自 TDLib 回复（字段完整）：复用 with_mute_for 只改
                        // 静音时长，再按 td_api.tl 的 setChatNotificationSettings 形状发请求。
                        let settings = super::chat_list_actions::with_mute_for(current, mute_for);
                        self.send(json!({
                            "@type": "setChatNotificationSettings",
                            "chat_id": chat_id,
                            "notification_settings": settings,
                            "@extra": format!("chat_menu:mute:{chat_id}"),
                        }));
                        return;
                    }
                }
            }
        }

        // 发送身份选择器：可用身份列表（chatMessageSenders）与切换确认（ok）。
        if let Some(chat_id) = extra
            .strip_prefix("chat_senders:")
            .and_then(|rest| rest.parse::<i64>().ok())
        {
            if kind == "chatMessageSenders" {
                self.on_chat_senders(chat_id, &update);
            } else if kind == "ok" {
                // 切换成功：真正的新身份由 updateChatMessageSender 推回来。
                self.request_chat_senders(chat_id);
            }
            return;
        }
        if extra.starts_with("chat_sender_set:") && kind == "ok" {
            return;
        }

        if self.handle_group_edit_response(&kind, &extra, &update) {
            return;
        }
        if self.handle_settings_response(&kind, &extra, &update) {
            return;
        }
        if self.handle_report_chat_response(&kind, &update) {
            return;
        }
        if self.handle_sticker_set_response(&kind, &extra, &update) {
            return;
        }
        if self.on_p0_response(&kind, &extra, &update) {
            return;
        }
        // 社区（Community）请求回包：全部带 `community:` 前缀的 @extra
        // （getCommunityFullInfo / getChat / getSupergroup / set* / delete）。
        // 在通用 match 之前拦截，避免 getChat / ok 同时被资料页、设置页分支处理。
        if extra.starts_with("community:") && self.handle_community_response(&kind, &update, &extra)
        {
            return;
        }
        // 故事请求回包（请求 key 见 app/stories.rs）：活跃动态 / 发布页动态 / 单条完整故事。
        if extra.starts_with("story_active:") {
            self.story_store.apply_active_stories(&update);
            return;
        }
        if let Some(chat_id) = extra
            .strip_prefix("story_posted:")
            .and_then(|rest| rest.parse::<i64>().ok())
        {
            self.story_store.apply_posted_stories(chat_id, &update);
            return;
        }
        if extra.starts_with("story_full:") {
            // 打开播放器前按 id 补的完整 story：响应就是 story 对象本身；
            // 播放列表里同 id 的 storyInfo 占位要换成它（含封面 / 文案 / 互动信息）。
            let story = update.get("story").unwrap_or(&update);
            self.story_store.apply_story(story);
            // 播放器正停在这条上时把内容换进去（打开时拿到的只是占位）。
            self.refresh_viewer_story(story);
            return;
        }
        // 播放器动作回包（复制链接 / 回复 / 反应 / 分享 / 观看者）：请求 key 见
        // app/stories.rs 的 story_request_key，本文件只做前缀分发。
        if extra.starts_with("story_link:")
            || extra.starts_with("story_reply:")
            || extra.starts_with("story_reaction:")
            || extra.starts_with("story_share:")
            || extra.starts_with("story_viewers:")
        {
            self.handle_story_extra_response(&kind, &extra, &update);
            return;
        }
        self.handle_settings_update(&kind, &update);

        // 2FA 恢复码：requestAuthenticationPasswordRecovery 的返回值（不是授权态）。
        if kind == "emailAddressAuthenticationCodeInfo" && extra == "auth_password_recovery" {
            self.auth.recovery_email_pattern = recovery_email_pattern_from_json(&update);
            self.auth.recovery_code.clear();
            self.auth.clear_pending();
            self.view = AuthView::PasswordRecovery;
            return;
        }

        match kind.as_str() {
            "updateAuthorizationState" => {
                let state = update
                    .get("authorization_state")
                    .cloned()
                    .unwrap_or(Value::Null);
                self.auth.set_state(&state);
                self.apply_auth_state();
            }
            "countries" => self.auth.set_countries(&update),
            "localizationTargetInfo" => self.on_language_packs(&update),
            "languagePackStrings" => self.on_language_pack_strings(&update, &extra),
            "updateLanguagePackStrings" => self.on_language_pack_update(&update),
            other if other.starts_with("authorizationState") => {
                // getAuthorizationState 的返回值（不是 update）：同样按授权态处理
                self.auth.set_state(&update);
                self.apply_auth_state();
            }
            "updateConnectionState" => {
                let next = connection_state_from_json(&update);
                // 网络断开 / 恢复在这里 toast；标题栏与会话页头的状态文案每帧读
                // `self.connection`，不在这里改。
                if next == ConnectionState::WaitingForNetwork
                    && self.connection != ConnectionState::WaitingForNetwork
                {
                    crate::ui::components::toast::warning("网络已断开，正在等待连接");
                } else if self.connection == ConnectionState::WaitingForNetwork
                    && next == ConnectionState::Ready
                {
                    crate::ui::components::toast::success("网络已恢复");
                }
                self.connection = next;
            }
            "updateUserStatus" => {
                // TDLib 的在线 / 离线变化只走这条 update（updateUser 只在资料字段变化时下发）。
                // 更新缓存 User.Status，在线点与状态文案由各页面读取缓存刷新。
                let Some(user_id) = crate::store::models::int_field(&update, "user_id") else {
                    return;
                };
                let Some(status) = update.get("status") else {
                    return;
                };
                let Some(info) = self.users.get_mut(&user_id) else {
                    // 用户对象还没缓存：状态会随之后的 updateUser / getUser 一起到达。
                    return;
                };
                info.apply_status(status);
                let info = info.clone();
                // 会话列表在线点 / 状态文案（ChatStore 按新的 UserInfo 重算 status_text）。
                self.chats.apply_user(&info);
                // 联系人列表行内也存了一份 online，需要重建一次。
                if self.contact_ids.contains(&user_id) {
                    self.rebuild_contacts();
                }
                // 资料页正开着这个人（含自己的资料页）。
                if let Some(data) = self.profile_page.as_mut() {
                    if data.id == user_id
                        || (data.kind == ProfileKind::Own && self.self_user_id == Some(user_id))
                    {
                        profile_store::apply_user(data, &info);
                    }
                }
                // 自己的账号资料（账户菜单 / 编辑资料页）也同步。
                if self.self_user_id == Some(user_id) {
                    self.sync_active_account_profile(&info);
                }
                // 消息行不展示在线点，这里不重建消息发送者，避免每条状态 update 触发全量重建。
            }
            "updateUser" => {
                if let Some(info) = update.get("user").and_then(UserInfo::from_json) {
                    let id = info.id;
                    let is_me = self.self_user_id == Some(id);
                    if is_me {
                        // 自己的私聊在 TDLib 里是普通 chatTypePrivate（标题是自己的名字）：
                        // 知道 id 之后立刻把会话标成收藏夹，列表 / 页头 / 资料页都靠这个。
                        self.chats.set_self_user(id);
                        self.server.profile.apply_user(
                            update.get("user").unwrap_or(&update),
                        );
                        self.project_profile();
                    }
                    self.users.insert(id, info.clone());
                    self.chats.apply_user(&info);
                    if is_me {
                        if !self.settings.account_extra.avatar_accent_customized {
                            self.settings.account_extra.avatar_accent = info.accent as usize;
                        }
                        self.profile = (
                            info.display(),
                            info.username.clone().unwrap_or_default(),
                            self.settings.account_extra.avatar_accent as u8,
                        );
                        self.sync_active_account_profile(&info);
                        self.adopt_self_photo(info.photo.clone());
                        if let Some(data) = self.profile_page.as_mut() {
                            if data.kind == ProfileKind::Own {
                                profile_store::apply_user(data, &info);
                            }
                        }
                    }
                    if self.contact_ids.contains(&id) {
                        self.rebuild_contacts();
                    }
                    if !self.messages.is_empty() {
                        self.rebuild_message_senders();
                    }
                    // 资料页正开着这个人：昵称 / 用户名 / 在线状态原地刷新
                    if let Some(data) = self.profile_page.as_mut() {
                        if data.id == id {
                            profile_store::apply_user(data, &info);
                        }
                    }
                    // 会员 emoji 状态 / 机构认证图标可能在这次 updateUser 里变了
                    self.ensure_profile_custom_emojis();
                    // 自己的 is_premium 变化：贴纸面板的锁标与点击拦截立刻跟着变。
                    if is_me {
                        self.emoji_media_refresh_premium_user();
                    }
                }
            }
            "user" => {
                // getMe / getUser 的返回值：TDLib 两种形态都有——`getUser` 的响应就是
                // user 对象本身（字段平铺），而部分封装会包一层 `user`；两种都接受。
                let payload = update.get("user").unwrap_or(&update);
                if let Some(info) = UserInfo::from_json(payload) {
                    let id = info.id;
            self.users.insert(id, info.clone());
            self.chats.apply_user(&info);
            self.refresh_autodelete_member_names();
            if extra == "get_me" || extra == "getMe:menu" {
                        self.self_user_id = Some(id);
                        self.chats.set_self_user(id);
                        self.queue.push(
                            "getStarTransactions:menu".to_owned(),
                            Priority::Low,
                            td::get_star_transactions(
                                td::MessageSender::messageSenderUser { user_id: id },
                                String::new(),
                                String::new(),
                                1,
                            )
                            .direction(td::TransactionDirection::transactionDirectionIncoming),
                        );
                        self.adopt_self_photo(info.photo.clone());
                        // 设置 → 编辑个人资料：用真实数据覆盖默认示例值（只同步一次，
                        // 之后以用户编辑的草稿为准；settings.json 里还留着示例名时也算没同步过）
                        let sample = crate::settings::ProfileSettings::default();
                        let untouched = self.settings.profile.first_name == sample.first_name
                            && self.settings.profile.username == sample.username;
                        self.server.profile.apply_user(payload);
                        self.project_profile();
                        if !self.profile_synced || untouched {
                            self.profile_synced = true;
                            self.settings.profile.first_name = info.first_name.clone();
                            self.settings.profile.last_name = info.last_name.clone();
                            self.settings.profile.username =
                                info.username.clone().unwrap_or_default();
                            if let Some(phone) = &info.phone {
                                self.settings.profile.phone = phone.clone();
                            }
                        }
                        // 自己的资料页正开着时同步刷新
                        if let Some(data) = self.profile_page.as_mut() {
                            if data.kind == ProfileKind::Own {
                                profile_store::apply_user(data, &info);
                            }
                        }
                        // getContacts 可能先于 getMe 到达，联系人列表要重算一次（排除自己）
                        self.rebuild_contacts();
                        // getMe 之前打开的自资料页 id 还是占位值：补 full info 并同步身份。
                        if self
                            .profile_page
                            .as_ref()
                            .map(|data| data.kind == ProfileKind::Own)
                            .unwrap_or(false)
                        {
                            self.queue.push(
                                "getUserFullInfo:self".to_owned(),
                                Priority::High,
                                td::get_user_full_info(id),
                            );
                        }
                    }
                    // 任何 getUser / updateUser 回复：资料页正开着同一个人就原地刷新。
                    if let Some(data) = self.profile_page.as_mut() {
                        if data.id == id {
                            profile_store::apply_user(data, &info);
                        }
                    }
                    if extra == "get_me" || self.self_user_id == Some(id) {
                        if !self.settings.account_extra.avatar_accent_customized {
                            self.settings.account_extra.avatar_accent = info.accent as usize;
                        }
                        self.profile = (
                            info.display(),
                            info.username.clone().unwrap_or_default(),
                            self.settings.account_extra.avatar_accent as u8,
                        );
                        self.sync_active_account_profile(&info);
                        self.sync_own_profile_page();
                        // 自资料页在 getMe 之前打开时 chat id 还是 None：补 chat id 并补发
                        // 动态 / 归档动态请求，否则两个标签会一直空着。
                        self.request_own_profile_media();
                    }
                    if extra == "contact_user" || self.contact_ids.contains(&id) {
                        self.rebuild_contacts();
                    }
                    if extra == "message_user" {
                        self.rebuild_message_senders();
                    }
                    if extra.starts_with("profile_user:") {
                        self.rebuild_profile_members();
                    }
                    self.ensure_profile_custom_emojis();
                    if extra == "get_me" || self.self_user_id == Some(id) {
                        self.emoji_media_refresh_premium_user();
                    }
                    if self.server.privacy.loaded {
                        self.project_privacy();
                    }
                    if extra.starts_with("gift_peer_user:") {
                        self.refresh_profile_gift_parties();
                    }
                }
            }
            "chat" if extra == "story_self_chat" => {
                // 自己的私聊：标题栏自己的故事环。
                if let Some(chat_id) = chat_id_from_json(&update) {
                    self.story_store.set_self_chat(chat_id);
                    self.queue.push(
                        format!("story_active:{chat_id}"),
                        Priority::Low,
                        td::get_chat_active_stories(chat_id),
                    );
                }
            }
            "chat" if extra.starts_with("createPrivateChat:") => {
                // 私聊 createdPrivateChat 的返回值：拿 chat id 去问共享媒体计数。
                //
                // 第二层防御（V1）：只有当前资料页**确实要普通私聊**（User / Bot，判定只问
                // `ProfileData::uses_private_chat`）且回复里的 user id 就是这一页的人时，
                // 才允许写 chat_id / profile_media_chat 并补发计数与媒体请求。
                // 秘密聊天页整条丢弃：它的 chat id 是秘密会话自己的，普通私聊 id 一旦
                // 写进去，共享媒体 / 阅后即焚 / 复制 JSON 全部串到普通聊天上
                // （2601-2608 的 sharedMediaChatId 也不回落到普通私聊）。
                let Some(user_id) = extra
                    .strip_prefix("createPrivateChat:")
                    .and_then(|rest| rest.parse::<i64>().ok())
                else {
                    return;
                };
                let wanted = self
                    .profile_page
                    .as_ref()
                    .map(|data| data.uses_private_chat() && data.id == user_id)
                    .unwrap_or(false);
                if !wanted {
                    eprintln!(
                        "[profile] 忽略 createPrivateChat 回复（当前资料页不需要普通私聊）: {extra}"
                    );
                    return;
                }
                if let Some(chat_id) = chat_id_from_json(&update) {
                    // 私聊的 chat 对象也带标题 / 头像（对端 user 未缓存时的兜底）。
                    if let Some(item) = crate::store::models::chat_from_json(&update) {
                        if let Some(data) = self.profile_page.as_mut() {
                            if data.chat_id == Some(chat_id) {
                                if !item.title.is_empty() {
                                    data.title = item.title.clone();
                                }
                                if item.photo.is_some() {
                                    data.photo = item.photo.clone();
                                }
                            }
                            // 私聊 chat 级字段（保护内容 / 资料页背景 emoji / chat id）：
                            // 联系人列表进入资料页时还没有 chat 对象，这里补上。
                            profile_store::apply_chat_profile_fields(data, &item);
                        }
                    }
                    self.request_profile_counts(chat_id);
                    // 私聊资料页的共享媒体也要这个 chat id 才能查。
                    self.profile_media_chat = Some(chat_id);
                    self.request_profile_media_for_active_tab();
                    // 私聊的资料页也要头像故事环 / 动态 tab。
                    self.request_profile_private_details(chat_id);
                }
            }
            "secretChat" => {
                // getSecretChat 的回复（key = `profile_secret_chat:{对端 user id}`）：
                // key_hash → 加密密钥卡；state 为 Closed 时清掉密钥 / 自动删除入口
                // （见 store::profile::apply_secret_chat）。同一个回包也把加密状态落进
                // ChatStore：底栏状态条（Pending / Closed）就是靠它。
                self.apply_secret_chat_state(&update);
                // 按 user id + 页面种类对号入座：切页后迟到的回复不能写进别人的资料页。
                let Some(user_id) = extra
                    .strip_prefix("profile_secret_chat:")
                    .and_then(|rest| rest.parse::<i64>().ok())
                else {
                    return;
                };
                if let Some(data) = self.profile_page.as_mut() {
                    if data.kind == ProfileKind::Secret && data.id == user_id {
                        profile_store::apply_secret_chat(data, &update);
                    }
                }
            }
            "updateSecretChat" => {
                // 秘密聊天状态变化（Pending → Ready / Closed）。TDLib 文档保证这条
                // update 在 secret chat id 出现在会话之前到达，所以 ChatStore 先按
                // secret chat id 缓存，会话落地时回填（见 ChatStore::apply_secret_chat）。
                let secret = update.get("secret_chat").unwrap_or(&update);
                self.apply_secret_chat_state(secret);
            }
            "chat" if extra.starts_with("profile_personal_chat:") => {
                // 个人频道卡：getChat 的回复（部分封装会包一层 chat，两种都接受）。
                let chat = update.get("chat").unwrap_or(&update);
                if let Some(data) = self.profile_page.as_mut() {
                    profile_store::apply_personal_chat(data, chat);
                }
                // 个人频道是超级群：再取一次成员数当订阅数。
                if let Some(item) = crate::store::models::chat_from_json(chat) {
                    if let Some(supergroup_id) = item.supergroup_id {
                        self.queue.push(
                            format!("profile_personal_supergroup:{supergroup_id}"),
                            Priority::Normal,
                            td::get_supergroup(supergroup_id),
                        );
                    }
                }
            }
            "supergroupFullInfo" => {
                // getSupergroupFullInfo 的显式回复：简介 / 成员数 / 礼物数。
                self.note_emoji_media_group_info(&extra, &update);
                let target = crate::store::models::int_field(&update, "supergroup_id").or_else(|| {
                    extra
                        .strip_prefix("profile_supergroup_full:")
                        .and_then(|rest| rest.parse::<i64>().ok())
                });
                // 讨论组 / 频道私聊的会话 id（底栏侧键）走全局缓存。
                if let Some(supergroup_id) = target {
                    self.membership
                        .apply_supergroup_full(supergroup_id, &update);
                }
                if let Some(data) = self.profile_page.as_mut() {
                    if target.is_some() && data.supergroup_id == target {
                        profile_store::apply_chat_full(data, &update);
                    }
                }
            }
            "basicGroupFullInfo" => {
                // getBasicGroupFullInfo 的显式回复：普通群没有 member_count，
                // 成员数用 members 数组长度表达。
                let target = crate::store::models::int_field(&update, "basic_group_id").or_else(|| {
                    extra
                        .strip_prefix("profile_basic_full:")
                        .and_then(|rest| rest.parse::<i64>().ok())
                });
                if let Some(data) = self.profile_page.as_mut() {
                    if target.is_some() && data.basic_group_id == target {
                        profile_store::apply_chat_full(data, &update);
                    }
                }
            }
            // 社区缓存：updateCommunity 里 have_access == false 时从缓存删除；
            // updateCommunityFullInfo 合并 full info（详情弹窗 / 入口卡副标题的数据源）。
            "updateCommunity" => {
                let _ = crate::store::community::apply_update(&update);
            }
            "updateCommunityFullInfo" => {
                let _ = crate::store::community::apply_full_update(&update);
            }
            // 故事：会话活跃动态推送（圆环 / 顶部横条 / 播放器抽屉的数据源）。
            "updateChatActiveStories" => {
                if let Some(active) = update.get("active_stories") {
                    self.story_store.apply_active_stories(active);
                }
            }
            "updateSupergroupFullInfo" | "updateBasicGroupFullInfo" => {
                // 频道 / 群组的简介 / 成员数 / 位置（TDLib 在 getChat 之后自动推送）。
                // 推送是全局的：必须按 supergroup_id / basic_group_id 对号入座，
                // 否则同步期任意一个群的全量信息都会覆盖当前打开的资料页（含自资料页）。
                let is_supergroup = kind == "updateSupergroupFullInfo";
                let target = if is_supergroup {
                    crate::store::models::int_field(&update, "supergroup_id")
                } else {
                    crate::store::models::int_field(&update, "basic_group_id")
                };
                let full = update
                    .get("supergroup_full_info")
                    .or_else(|| update.get("basic_group_full_info"));
                // 讨论组 / 频道私聊的会话 id（底栏侧键）走全局缓存：TDLib 在 getChat
                // 之后会自动推这条 update，不需要每个会话单独再拉一次。
                if is_supergroup {
                    if let (Some(full), Some(target)) = (full, target) {
                        self.membership.apply_supergroup_full(target, full);
                    }
                }
                if let (Some(full), Some(data), Some(target)) = (full, self.profile_page.as_mut(), target)
                {
                    let matches = if is_supergroup {
                        data.supergroup_id == Some(target)
                    } else {
                        data.basic_group_id == Some(target)
                    };
                    if matches {
                        profile_store::apply_chat_full(data, full);
                    }
                }
            }
            "foundChatMessages" => {
                // searchChatMessages 的回包是 foundChatMessages（不是 messages）：置顶完整列表
                if let Some((chat_id, generation)) = extra
                    .strip_prefix("pinned_all:")
                    .and_then(|rest| rest.split_once(':'))
                {
                    if let (Ok(chat_id), Ok(generation)) =
                        (chat_id.parse::<i64>(), generation.parse::<u64>())
                    {
                        let list: Vec<Value> = update
                            .get("messages")
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default();
                        self.on_pinned_list(chat_id, generation, &list);
                    }
                    return;
                }
                if extra.starts_with("music_queue:") {
                    self.on_chat_music_queue(&extra, &update);
                    return;
                }
                // 资料页两种 `searchChatMessages` 回复共用这个类型：
                // - `count:{chat_id}:{filter}`：limit=1 的计数请求，只读 total_count 写回标签
                //   （getChatMessageCount 对普通会话会 400，所以计数走 searchChatMessages）；
                // - `profile_media:{chat_id}:{tab}[:{from}]`：limit=30 的内容请求，填进对应标签。
                // 两种都按 chat id 对号入座：切页后旧响应不能把别人的计数 / 媒体贴进来。
                if let Some(rest) = extra.strip_prefix("count:") {
                    let mut parts = rest.splitn(2, ':');
                    let chat_id = parts.next().and_then(|id| id.parse::<i64>().ok());
                    let key = parts.next().unwrap_or_default().to_owned();
                    let Some(chat_id) = chat_id else { return };
                    if !self.profile_matches_chat(chat_id) {
                        return;
                    }
                    let total = update
                        .get("total_count")
                        .and_then(Value::as_i64)
                        .unwrap_or(0)
                        .clamp(0, i32::MAX as i64) as i32;
                    if let Some(data) = self.profile_page.as_mut() {
                        // 私聊的 chat id 是 createPrivateChat 才拿到的（联系人列表进入时
                        // 资料页还没有 chat_id）：顺手补上，后续动态 / 成员才对得上。
                        if data.chat_id.is_none() {
                            data.chat_id = Some(chat_id);
                        }
                        profile_store::apply_tab_count(data, &key, total);
                    }
                    // 计数把标签栏拉出来了：顺手把当前标签的内容也请求上。
                    // 打开资料页时标签栏还是空的，request_profile_media_for_active_tab
                    self.request_profile_media_for_active_tab();
                    return;
                }
                let Some(rest) = extra.strip_prefix("profile_media:") else {
                    return;
                };
                let mut parts = rest.splitn(3, ':');
                let Some(chat_id) = parts.next().and_then(|id| id.parse::<i64>().ok()) else {
                    return;
                };
                let tab = parts
                    .next()
                    .and_then(|name| ProfileTabKey::from_key(&name.to_ascii_lowercase()));
                let Some(tab) = tab else {
                    return;
                };
                if !self.profile_matches_chat(chat_id) {
                    return;
                }
                if let Some(data) = self.profile_page.as_mut() {
                    if let Some(messages) = update.get("messages").and_then(Value::as_array) {
                        let (media, files, links, music, voice) =
                            media_tiles_from_messages(messages);
                        // 回来的旧条目会被整段丢掉——列表看起来「翻页了但没变」，
                        // 也就是「后续内容加载不出来」。是否继续翻只由服务端游标
                        // （`next_from_message_id == 0`）和失败 / 超时收敛决定。
                        if !media.is_empty() {
                            data.media.extend(media);
                        }
                        if !files.is_empty() {
                            data.files.extend(files);
                        }
                        if !links.is_empty() {
                            data.links.extend(links);
                        }
                        if !music.is_empty() {
                            data.music.extend(music);
                        }
                        if !voice.is_empty() {
                            data.voice.extend(voice);
                        }
                    }
                    // 下一页游标（0 = 没有更多）：记下来「加载更多」才能继续翻，
                    // 同时标记该标签首页已请求过，切标签不再重复拉。
                    let next = update
                        .get("next_from_message_id")
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    // 服务端把同一个游标回给我们时不能继续排下一页，否则「加载更多」
                    // 哨兵会一帧一页地无限翻；按「没有更多」收敛。
                    let previous = data.media_cursor.insert(tab, next.max(0));
                    if next > 0 && previous == Some(next) {
                        data.media_cursor.insert(tab, 0);
                    }
                    // 这一页回来了：清掉在飞标记，标签底部的加载行随之收敛。
                    data.media_pending.remove(&tab);
                    if data.chat_id.is_none() {
                        data.chat_id = Some(chat_id);
                    }
                    profile_store::rebuild_tabs(data);
                }
                // 一页回来了：加载行 / 错误态都收敛（标签的 UI 生命周期由 App 持有）。
                self.profile_ui.set_tab_loading_more(tab, false);
                self.profile_ui.set_tab_error(tab, None);
            }
            "count" => {
                if let Some(rest) = extra.strip_prefix("pinned_count:") {
                    if let Some((chat_id, generation)) = rest.split_once(':') {
                        if let (Ok(chat_id), Ok(generation)) =
                            (chat_id.parse::<i64>(), generation.parse::<u64>())
                        {
                            self.on_pinned_count(chat_id, generation, count_response_from_json(&update));
                        }
                    }
                    return;
                }
                // `getChatMessageCount` 的返回值（@type 是 count）：并进资料页标签计数。
                // 资料页现在走 searchChatMessages 的 total_count（见 foundChatMessages 分支），
                // 这条分支保留给仍会回 `count` 的封装，行为与那边保持一致。
                let Some(rest) = extra.strip_prefix("count:") else {
                    return;
                };
                let mut parts = rest.splitn(2, ':');
                let Some(chat_id) = parts.next().and_then(|v| v.parse::<i64>().ok()) else {
                    return;
                };
                let key = parts.next().unwrap_or_default().to_owned();
                if !self.profile_matches_chat(chat_id) {
                    return;
                }
                let count = count_response_from_json(&update);
                if let Some(data) = self.profile_page.as_mut() {
                    // 私聊 chat id 可能还没写进资料页（createPrivateChat 尚未回来）：
                    // 先补上，否则计数回一次就丢一次（在飞数量也永远不收敛）。
                    if data.chat_id.is_none() {
                        data.chat_id = Some(chat_id);
                    }
                    profile_store::apply_tab_count(data, &key, count);
                }
            }
            "optionValueString" => {
                // getOption("version")：设置主页版本行
                if extra == "getOption:version" {
                    self.tdlib_version = option_string_value_from_json(&update).unwrap_or_default();
                    self.note_tdlib_version(&self.tdlib_version);
                }
                // getOption("animation_search_bot_username")：GIF 面板的搜索机器人用户名。
                self.note_emoji_media_gif_bot(&extra, &update);
            }
            "updateOption" => {
                // 版本号变化（客户端升级）时同步
                if let Some(value) = version_option_from_json(&update) {
                    self.tdlib_version = value;
                    self.note_tdlib_version(&self.tdlib_version);
                }
            }
            "starTransactions" => {
                // 设置主页 Stars 余额：starTransactions.star_amount 是 starAmount 对象，
                // 余额在 star_count（int53）里；流水条目本身没有 balance 字段。
                if extra == "getStarTransactions:menu" {
                    if let Some(balance) = star_balance_from_json(&update) {
                        self.settings.wallet.stars_balance =
                            balance.clamp(0, u32::MAX as i64) as u32;
                    }
                }
            }
            "tonWalletTransactions" if extra == "getTonWalletTransactions:menu" => {
                if let Some(amount) = gram_amount_from_json(&update) {
                    self.settings.wallet.gram_balance =
                        crate::settings::server::format_gram(amount as f64 / 1_000_000_000.0);
                }
            }
            "tonWalletState" if extra == "loadTonWalletState:menu" => {
                self.server.wallet.unavailable = false;
                if let Some(state) = update.get("state") {
                    self.server.wallet.state = crate::settings::server::WalletState::from_json(state);
                    self.project_wallet();
                }
            }
            "profilePhotos" | "chatPhotos" => {
                // getUserProfilePhotos 的返回值：取第一张当头像。
                // 必须按 extra 里的 user id 对号入座：慢回复到达时页面可能已经换成别人，
                let target = extra.rsplit_once(':').map(|(_, id)| id);
                let me = self.self_user_id;
                if let Some(data) = self.profile_page.as_mut() {
                    let matches = match target {
                        Some("self") => data.kind == ProfileKind::Own,
                        Some(id) => id
                            .parse::<i64>()
                            .ok()
                            .map(|id| {
                                id == data.id
                                    || (data.kind == ProfileKind::Own && Some(id) == me)
                            })
                            .unwrap_or(false),
                        None => false,
                    };
                    if matches {
                        profile_store::apply_profile_photos(data, &update);
                    }
                }
            }
            "audios" | "userProfileAudios" => {
                // getUserProfileAudios 的返回值：这个用户的整份资料音乐（资料页音乐卡播放用）。
                // 兼容版本的返回类型名也可能写作 userProfileAudios，`audios` 字段名不变。
                if extra.starts_with("profile_audios:") {
                    self.on_profile_audios(&extra, &update);
                }
            }
            "chat" => {
                // getChat 在当前 TDLib 直接返回平铺的 chat；旧封装可能再包一层 chat。
                let chat = update
                    .get("chat")
                    .filter(|chat| chat.get("@type").and_then(Value::as_str) == Some("chat"))
                    .unwrap_or(&update);
                if chat.get("@type").and_then(Value::as_str) == Some("chat") {
                    // searchPublicChat 回包：GIF 搜索机器人的 user id（只认自己的 key）。
                    self.note_emoji_media_bot_chat(&extra, chat);
                    if std::env::var_os("TD_PROFILE_DEBUG").is_some() { eprintln!("[profile-debug] getChat parse enter"); }
                    // 发送权限（`chat.permissions.can_send_basic_messages`）：底栏「静音 / 被限制发言」用。
                    if let Some(id) = crate::store::models::int_field(chat, "id") {
                        let can_send = chat
                            .pointer("/permissions/can_send_basic_messages")
                            .and_then(Value::as_bool)
                            .unwrap_or(true);
                        self.membership.set_chat_can_send(id, can_send);
                        // 邀请权限（非管理员成员能否把机器人拉进群）。
                        let can_invite = chat
                            .pointer("/permissions/can_invite_users")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        self.membership.set_chat_can_invite_users(id, can_invite);
                    }
                    if let Some(item) = crate::store::models::chat_from_json(chat) {
                        // getChat 返回的 chat 不带 full info，简介/成员数随后单独刷新。
                        if let Some(data) = self.profile_page.as_mut() {
                            if data.chat_id == Some(item.id) {
                                if !item.title.is_empty() {
                                    data.title = item.title.clone();
                                }
                                if item.photo.is_some() {
                                    data.photo = item.photo.clone();
                                }
                                data.verified = item.verified;
                                data.scam = item.scam;
                                data.fake = item.fake;
                                data.verify_emoji = item.verification_icon;
                            }
                        }
                        let item_id = item.id;
                        self.chats.insert_from_json(chat, &self.users);
                        // 共同群组：getChat 回来 → 按服务端顺序重建列表（之前只有 id）。
                        if extra.starts_with("profile_common_chat:") {
                            self.rebuild_profile_common_groups();
                        }
                        if extra.starts_with("gift_peer_chat:") {
                            self.refresh_profile_gift_parties();
                        }
                        // 候选频道详情（getChat 回包）：标题 / 头像 / 头像底色一起刷新。
                        self.refresh_personal_chat_candidate(item_id);
                        if !self.messages.is_empty() {
                            if std::env::var_os("TD_PROFILE_DEBUG").is_some() { eprintln!("[profile-debug] getChat rebuild senders enter"); }
                            self.rebuild_message_senders();
                            if std::env::var_os("TD_PROFILE_DEBUG").is_some() { eprintln!("[profile-debug] getChat rebuild senders done"); }
                        }
                    }
                    if self.server.privacy.loaded {
                        if std::env::var_os("TD_PROFILE_DEBUG").is_some() { eprintln!("[profile-debug] getChat privacy enter"); }
                        self.project_privacy();
                        if std::env::var_os("TD_PROFILE_DEBUG").is_some() { eprintln!("[profile-debug] getChat privacy done"); }
                    }
                }
            }
            "users" => {
                // getContacts 的返回值：只有 id，详情从 users 表取或逐个 getUser
                if extra == "get_contacts" {
                    let ids: Vec<i64> = contact_ids_from_json(&update);
                    self.contact_ids = ids;
                    let pending: Vec<i64> = self.contact_ids.iter().copied().take(500).collect();
                    for id in pending {
                        if !self.users.contains_key(&id) && self.requested_contact_users.insert(id)
                        {
                            self.queue.push(
                                format!("getUser:{id}"),
                                Priority::Normal,
                                td::get_user(id),
                            );
                        }
                    }
                    self.rebuild_contacts();
                }
            }
            "ok" => {
                // 收藏 / 移除最近 / 保存动图的动作回包：本地落状态 + toast。
                self.note_emoji_media_ok(&extra);
                if let Some(rest) = extra.strip_prefix("topics_list:") {
                    // loadDirectMessagesChatTopics 返回 ok：话题本身走 updateDirectMessagesChatTopic。
                    if let Some((chat_id, generation)) = rest.split_once(':') {
                        if let (Ok(chat_id), Ok(generation)) =
                            (chat_id.parse::<i64>(), generation.parse::<u64>())
                        {
                            self.on_direct_messages_topics_loaded(chat_id, generation);
                        }
                    }
                    return;
                }
                if extra.starts_with("profile_audio_add:") {
                    crate::ui::components::toast::success("已保存到我的资料");
                    // 列表在服务端变了：丢缓存，下次点卡片按最新资料音乐重新拉。
                    self.invalidate_profile_audios();
                    self.queue.push(
                        "getUserFullInfo:self".to_owned(),
                        Priority::Normal,
                        crate::tdlib::api::td_api::get_user_full_info(self.self_user_id.unwrap_or(0)),
                    );
                    return;
                }
                if let Some(file_id) = extra.strip_prefix("profile_audio_remove:") {
                    if let Ok(file_id) = file_id.parse::<i32>() {
                        if let Some(player) = self.music_player.as_mut() {
                            if let Some(index) = player.playlist.iter().position(|track| {
                                track.profile_owned && track.file_id == file_id
                            }) {
                                player.remove_from_playlist(index);
                            }
                        }
                    }
                    crate::ui::components::toast::success("已从我的资料移除");
                    // 列表在服务端变了：丢缓存，下次点卡片按最新资料音乐重新拉。
                    self.invalidate_profile_audios();
                    self.queue.push(
                        "getUserFullInfo:self".to_owned(),
                        Priority::Normal,
                        crate::tdlib::api::td_api::get_user_full_info(self.self_user_id.unwrap_or(0)),
                    );
                    return;
                }
                if let Some(chat_id) = extra
                    .strip_prefix("join_chat:")
                    .and_then(|rest| rest.parse::<i64>().ok())
                {
                    // joinChat 成功也可能回 ok（另一种回包是 chatJoinResultSuccess）。
                    self.membership.note_join_finished();
                    self.refresh_membership(chat_id);
                    return;
                }
                if extra.starts_with("set_emoji_status:") {
                    self.note_emoji_status_ok(&extra);
                    return;
                }
                // loadChats 返回 ok = 这一批推完了，但列表未必到底：继续补页。
                // 到底的唯一判据是 TDLib 的 404（错误分支置 exhausted），不再用
                // 「最多 20 页」的硬上限 —— 大账号会被它静默截断。
                if extra == "load_chats" || extra == "load_archived" {
                    let archived = extra == "load_archived";
                    // 首屏那批已经回来：即使一条会话都没有（空账号 / 新注册），
                    // 也说明列表不是「还在加载」，指示器必须收起。
                    if !archived {
                        self.chat_list_loading = false;
                    }
                    let exhausted = if archived {
                        self.archive_exhausted
                    } else {
                        self.chat_list_exhausted
                    };
                    if !exhausted {
                        // 连续这么多页都没有新会话：本轮先不补了，别再空转。
                        // 注意**不要**置 exhausted：那会让列表永远不再补页；
                        // 有新会话进来时计数会归零，补页自动恢复。
                        if self.chat_list_pages < CHAT_PAGES_WITHOUT_PROGRESS {
                            self.chat_list_pages += 1;
                            self.pending_chat_pages.push(archived);
                        }
                    }
                    // 顺序兜底：位置更新可能一条都不来，用有序 id 列表校准排序值。
                    self.request_chat_order(archived);
                }
                // 文件夹补页返回 ok：对比请求前后的会话总数判断这一页有没有进展；
                // 连续多页没进展就停一轮（EmptyLoadLimit），有新会话进来会自然恢复。
                if let Some(rest) = extra.strip_prefix("load_folder:") {
                    if let Ok(folder_id) = rest.parse::<i32>() {
                        let total = self.chats.len();
                        let paging = self.folder_paging.entry(folder_id).or_default();
                        if total > paging.base_len {
                            paging.empty_pages = 0;
                        } else {
                            paging.empty_pages = paging.empty_pages.saturating_add(1);
                        }
                        paging.base_len = total;
                        let keep_going = !paging.exhausted
                            && paging.empty_pages < CHAT_PAGES_WITHOUT_PROGRESS;
                        if keep_going {
                            self.pending_folder_pages.push(folder_id);
                        }
                    }
                }
            }
            "chats" => {
                // getChats 的返回值：只带有序的会话 id，用来校准列表顺序与归档归属。
                if let Some(archived) = extra.strip_prefix("chat_order:") {
                    let archived = archived.starts_with('1');
                    if let Some(ids) = chat_order_ids_from_json(&update) {
                        self.chats.apply_list_order(&ids, archived);
                        if archived {
                            self.archive_count = self.chats.archived_count() as i32;
                        }
                    }
                }
                // 共同群组：TDLib 1.8.70 只回 `Chats{total_count, chat_ids}`，标题 /
                // 头像要从本地 chat 缓存补；迟到响应只能写回当前仍打开的同 ID 资料页。
                let target = extra
                    .strip_prefix("profile_groups_in_common:")
                    .and_then(|rest| rest.parse::<i64>().ok());
                if let Some(target) = target {
                    let matches = self
                        .profile_page
                        .as_ref()
                        .map(|data| data.id == target)
                        .unwrap_or(false);
                    if matches {
                        let chats = &self.chats;
                        let missing = {
                            let Some(data) = self.profile_page.as_mut() else {
                                return;
                            };
                            profile_store::apply_common_chats(data, &update, |id| {
                                chats.get(id).map(profile_store::group_row_from_chat)
                            });
                            data.common_group_ids
                                .iter()
                                .filter(|id| chats.get(**id).is_none())
                                .copied()
                                .collect::<Vec<i64>>()
                        };
                        // 本地还没有快照的群：补 getChat，回包后按服务端顺序重建行。
                        for id in missing {
                            self.queue.push(
                                format!("profile_common_chat:{id}"),
                                Priority::Normal,
                                crate::tdlib::api::td_api::get_chat(id),
                            );
                        }
                    }
                }
            }
            "updateDefaultBackground" => {
                // 默认壁纸变了（登录后先来一条；之后 setDefaultBackground /
                // deleteDefaultBackground 成功也会推）：写进 store 的默认背景缓存，
                // 聊天区 / 壁纸页预览卡 / 页头渐隐带都按它绘制。
                // background 为 null = 用户删掉了默认背景（恢复默认）。
                let for_dark = update
                    .get("for_dark_theme")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let view = update
                    .get("background")
                    .filter(|background| !background.is_null())
                    .and_then(|background| {
                        crate::store::chat_background::ChatBackgroundView::from_background(
                            background, 0,
                        )
                    });
                crate::store::chat_background::set_default_background(for_dark, view);
            }
            "updateFile" => {
                // 头像 / custom emoji 下载进度：只有整份文件下载完成，才把落盘路径交给贴图模块
                if let Some(file) = update.get("file") {
                    self.queue.observe_download(&update);
                    note_avatar_file(file);
                    // 音乐播放器等待中的文件：完成则交路径，下载中则喂真实进度（不伪造百分比）。
                    self.note_music_file_update(file);
                    self.note_self_avatar_file(file);
                    // 非活动常驻账户的头像：账户切换页每一行都要有照片。
                    self.note_account_avatar_file(file);
                    self.note_custom_emoji_file(file);
                    self.note_reaction_anim_file(file);
                    self.note_emoji_media_file(file);
                    // 已下载完成的媒体文件：视频查看器 / 音乐 / 圆视频用它走本地快路径。
                    crate::store::media_files::note_file(file);
                    // 上传进度：TDLib 只在这里暴露 remote.is_uploading_* / uploaded_size。
                    self.queue.observe_upload(file, self.clock);
                    // TODO(egui): forward completed files into the ui media caches.
                }
            }
            "file" => {
                // downloadFile / getFile 的回复本身就是 file 对象（带 @extra）：
                // 和 updateFile 走同一套「下载完成才收」的判断。
                // 富文本地图瓦片（getMapThumbnailFile）先认领 @extra，再把文件交给通用缓存。
                if let Some(key) = extra.strip_prefix("map_thumb:") {
                    self.on_map_thumbnail(key, &update);
                }
                self.queue.observe_download(&update);
                note_avatar_file(&update);
                // 与 updateFile 同一个入口：完成给路径，下载中喂进度。
                self.note_music_file_update(&update);
                self.note_self_avatar_file(&update);
                self.note_account_avatar_file(&update);
                self.note_custom_emoji_file(&update);
                self.note_reaction_anim_file(&update);
                self.note_emoji_media_file(&update);
                crate::store::media_files::note_file(&update);
                self.queue.observe_upload(&update, self.clock);
                // TODO(egui): forward completed files into the ui media caches.
            }
            "userFullInfo" => {
                // getUserFullInfo 的返回值就是 userFullInfo 本身（部分封装会再包一层
                // `user_full_info`）；`user_id` 新版 TDLib 可能不返回，用请求 key 兜底。
                let full = update.get("user_full_info").unwrap_or(&update);
                let response_id = crate::store::models::int_field(full, "user_id").or_else(|| {
                    extra
                        .strip_prefix("getUserFullInfo:")
                        .and_then(|rest| rest.parse::<i64>().ok())
                });
                // `set_chat_background` 只挂在 userFullInfo 上：「为此聊天设置了新壁纸」
                // 卡片的「移除 / 查看壁纸」判定要读它，所以回包必须先落进 users 表。
                // 不接这条的话缓存里永远是初始值 true，按钮会一直显示「移除」——
                // 即使对方已经把这张壁纸删掉了。
                self.apply_user_full_permissions(response_id, full);
                let me = self.self_user_id;
                if let Some(data) = self.profile_page.as_mut() {
                    // full info（别人的评级 / 卡片 / 头像会跑到自己资料页上）。
                    let matches = match response_id {
                        Some(id) => {
                            id == data.id
                                || (data.kind == ProfileKind::Own && Some(id) == me)
                        }
                        // 完全没有 id 字段时才退回「当前页」判断。
                        None => true,
                    };
                    if matches {
                        profile_store::apply_user_full(data, full);
                    }
                }
                if let Some(personal_chat_id) =
                    self.profile_page.as_ref().and_then(|data| data.personal_chat_id)
                {
                    self.request_profile_personal_chat(personal_chat_id);
                }
                self.ensure_profile_custom_emojis();
                // 账户头像（账户切换页）：userFullInfo 的 profile_photo 和 getMe 是同一张头像，
                // 也要落一份到账户目录（老账户靠这里的回包补齐）。
                if response_id.is_some() && response_id == self.self_user_id {
                    if let Some(photo) = full
                        .get("photo")
                        .filter(|photo| !photo.is_null())
                        .and_then(|photo| AvatarPhoto::from_profile_photo(photo, 160))
                    {
                        self.adopt_self_photo(Some(photo));
                    }
                }
            }
            "updateUserFullInfo" => {
                // getUserFullInfo 之后的增量推送：评级 / bot_info / 机构认证说明
                if let Some(full) = update.get("user_full_info") {
                    let response_id = crate::store::models::int_field(&update, "user_id");
                    self.apply_user_full_permissions(response_id, full);
                    let me = self.self_user_id;
                    if let Some(data) = self.profile_page.as_mut() {
                        let matches = match response_id {
                            Some(id) => {
                                id == data.id
                                    || (data.kind == ProfileKind::Own && Some(id) == me)
                            }
                            None => true,
                        };
                        if matches {
                            profile_store::apply_user_full(data, full);
                        }
                    }
                }
                if let Some(personal_chat_id) =
                    self.profile_page.as_ref().and_then(|data| data.personal_chat_id)
                {
                    self.request_profile_personal_chat(personal_chat_id);
                }
                self.ensure_profile_custom_emojis();
            }
            "updateChatEmojiStatus" => {
                // 超级群 / 频道自己的 emoji 状态（setChatEmojiStatus 设置的连续表情）：
                // 会话列表名称后的自定义 emoji 立刻跟着更新 / 清空。
                if let Some(chat_id) = crate::store::models::int_field(&update, "chat_id") {
                    let emoji = update
                        .get("emoji_status")
                        .filter(|status| !status.is_null())
                        .and_then(crate::store::models::emoji_status_custom_emoji_id);
                    self.chats.set_chat_emoji_status(chat_id, emoji);
                }
            }
            "updateSupergroup" => {
                // 频道 / 群组的认证标识（verification_status）只在 supergroup 对象上
                if let Some(supergroup) = update.get("supergroup") {
                    let supergroup_id = crate::store::models::int_field(supergroup, "id");
                    // 成员身份（status / join_by_request / 讨论组 / 频道私聊）走全局缓存：
                    // 会话底栏「加入 / 静音」按它判断。
                    self.membership.apply_supergroup(supergroup);
                    // 会话行同步认证 / 论坛 / 频道私信标（列表名称后的徽标数据源）。
                    if let Some(supergroup_id) = supergroup_id {
                        self.sync_chat_supergroup(supergroup_id);
                    }
                    // 论坛开关 / 布局变化：话题形态缓存整体失效，按新的 supergroup 重判。
                    self.invalidate_topic_modes();
                    if let Some(data) = self.profile_page.as_mut() {
                        if supergroup_id.is_some() && data.supergroup_id == supergroup_id {
                            profile_store::apply_supergroup(data, supergroup);
                        }
                    }
                }
                self.ensure_profile_custom_emojis();
            }
            "updateBasicGroup" => {
                // 普通群的成员状态（被移出 / 创建者离群）：底栏「加入」按钮的来源。
                if let Some(group) = update.get("basic_group") {
                    self.membership.apply_basic_group(group);
                }
            }
            "updateChatPermissions" => {
                // `chat.permissions.can_send_basic_messages`：底栏「被限制发言」的最后一道判断。
                if let (Some(chat_id), Some(permissions)) =
                    (crate::store::models::int_field(&update, "chat_id"), update.get("permissions"))
                {
                    let can_send = permissions
                        .get("can_send_basic_messages")
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    self.membership.set_chat_can_send(chat_id, can_send);
                    let can_invite = permissions
                        .get("can_invite_users")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    self.membership.set_chat_can_invite_users(chat_id, can_invite);
                }
                // 同一块 `chat.permissions` 还带着 `can_change_info`：管理员改了默认成员
                // 权限后，资料页「编辑群信息」入口要跟着变（ChatItem.can_change_info）。
                self.chats.apply(&update, &self.users);
            }
            "supergroup" => {
                // getSupergroup 的回复：认证标识 / 成员数 / 个人频道订阅数并进当前资料页
                if extra.starts_with("membership_supergroup:") {
                    self.membership.apply_supergroup(&update);
                }
                if extra.starts_with("topics_supergroup:") {
                    // 话题布局判定需要 is_forum / has_forum_tabs / has_forum_sidebar：
                    // 拿到后清空形态缓存，下一帧按新字段重新判定。
                    self.membership.apply_supergroup(&update);
                    self.invalidate_topic_modes();
                }
                if extra.starts_with("chat_meta_supergroup:") {
                    // 会话列表元信息补全：认证 / 论坛 / 频道私信标回填到会话行。
                    self.membership.apply_supergroup(&update);
                    if let Some(supergroup_id) = crate::store::models::int_field(&update, "id") {
                        self.sync_chat_supergroup(supergroup_id);
                    }
                }
                if extra.starts_with("chat_menu:supergroup:") {
                    if let Some(supergroup_id) = crate::store::models::int_field(&update, "id") {
                        self.chats.set_supergroup_public(
                            supergroup_id,
                            crate::store::models::supergroup_has_active_username(&update),
                        );
                    }
                }
                if let Some(supergroup_id) = extra
                    .strip_prefix("profile_supergroup:")
                    .and_then(|rest| rest.parse::<i64>().ok())
                {
                    if let Some(data) = self.profile_page.as_mut() {
                        if data.supergroup_id == Some(supergroup_id) {
                            profile_store::apply_supergroup(data, &update);
                        }
                    }
                }
                if extra.starts_with("profile_personal_supergroup:") {
                    if let Some(data) = self.profile_page.as_mut() {
                        profile_store::apply_personal_supergroup(data, &update);
                    }
                }
                self.ensure_profile_custom_emojis();
            }
            "basicGroup" => {
                // getBasicGroup 的回复：普通群成员状态（底栏「加入」按钮）。
                if extra.starts_with("membership_basic_group:") {
                    self.membership.apply_basic_group(&update);
                }
            }
            kind if kind.starts_with("chatJoinResult") => {
                // joinChat 的结果（TDLib 1.8.70 起返回 ChatJoinResult 而不是 ok）。
                if let Some(chat_id) = extra
                    .strip_prefix("join_chat:")
                    .and_then(|rest| rest.parse::<i64>().ok())
                {
                    self.handle_join_result(chat_id, &update);
                }
            }
            "chatActiveStories" => {
                // 头像故事环：getChatActiveStories（未读状态 + 动态数量）。
                // 按 chat id 对号入座：切到别人资料页后旧回复不能改当前头像故事环。
                let target = extra
                    .strip_prefix("profile_active_stories:")
                    .and_then(|rest| rest.parse::<i64>().ok());
                if let Some(target) = target {
                    if !self.profile_matches_chat(target) {
                        return;
                    }
                    if let Some(data) = self.profile_page.as_mut() {
                        profile_store::apply_active_stories(data, &update);
                    }
                }
            }
            "stories" => {
                // 归档动态 tab：getChatArchivedStories（只有自己的资料页有这一页）。
                // 和「动态」是两个接口，回包结构相同（stories 数组），按各自的 key 分流。
                if let Some(target) = extra
                    .strip_prefix("profile_archived_stories:")
                    .and_then(|rest| rest.parse::<i64>().ok())
                {
                    if !self.profile_matches_chat(target) {
                        return;
                    }
                    if let Some(data) = self.profile_page.as_mut() {
                        profile_store::apply_archived_stories(data, &update);
                    }
                    return;
                }
                // 动态 tab：getChatPostedToChatPageStories
                let target = extra
                    .strip_prefix("profile_posted_stories:")
                    .and_then(|rest| rest.parse::<i64>().ok());
                if let Some(target) = target {
                    if !self.profile_matches_chat(target) {
                        return;
                    }
                    if let Some(data) = self.profile_page.as_mut() {
                        profile_store::apply_posted_stories(data, &update);
                    }
                }
            }
            "chatMembers" => {
                // 成员 tab：getChatMembers 只给 user id，名字/头像靠 getUser 补。
                // 同样按 chat id 过滤，避免上一个群的成员表贴到当前资料页。
                let target = extra
                    .strip_prefix("profile_members:")
                    .and_then(|rest| rest.parse::<i64>().ok());
                if let Some(target) = target {
                    if !self.profile_matches_chat(target) {
                        return;
                    }
                    if let Some(data) = self.profile_page.as_mut() {
                        profile_store::apply_members(data, &update);
                    }
                    let ids = self
                        .profile_page
                        .as_ref()
                        .map(|data| data.member_ids.clone())
                        .unwrap_or_default();
                    for id in ids {
                        if !self.users.contains_key(&id) {
                            self.queue.push(
                                format!("profile_user:{id}"),
                                Priority::Low,
                                td::get_user(id),
                            );
                        }
                    }
                    self.rebuild_profile_members();
                }
            }

            "emojiStatusCustomEmojis" => {
                // recent/default/themed 都返回 custom emoji id；按来源分开保存。
                if matches!(extra.as_str(), "emoji_status_recent" | "emoji_status_choices" | "emoji_status_themed") {
                    let mut ids = emoji_status_custom_ids_from_json(&update);
                    if extra == "emoji_status_recent" {
                        self.emoji_recent_statuses = ids;
                    } else {
                        for id in ids.drain(..) {
                            if !self.emoji_status_choices.contains(&id) {
                                self.emoji_status_choices.push(id);
                            }
                        }
                    }
                    let choices = self
                        .emoji_recent_statuses
                        .iter()
                        .chain(self.emoji_status_choices.iter())
                        .copied()
                        .collect::<Vec<_>>();
                    self.ensure_custom_emojis(choices);
                }
            }
            "stickers" => {
                // 收藏 / 最近 / 贴纸搜索（getStickers）都回 stickers。
                self.note_emoji_media_stickers(&extra, &update);
                if extra.starts_with("emoji_custom_search:") {
                    self.note_emoji_search_stickers(&extra, &update);
                } else {
                    self.note_custom_emoji_stickers(&extra, &update);
                }
            }
            "stickerSets" | "trendingStickerSets" => {
                self.note_emoji_sticker_sets(&extra, &update);
                self.note_emoji_media_sticker_sets(&extra, &update);
            }
            "stickerSet" => {
                self.note_emoji_set(&extra, &update);
                self.note_emoji_media_set(&extra, &update);
            }
            "animations" => {
                self.note_emoji_media_gifs(&extra, &update);
            }
            "inlineQueryResults" => {
                // GIF 推荐 / 搜索：动图搜索机器人的 inline query 分页结果。
                self.note_emoji_media_inline_results(&extra, &update);
            }
            "updateSavedAnimations" => {
                // 已保存动图在别处变了：只失效，面板开着时按需重拉。
                self.emoji_media_invalidate_saved_animations();
            }
            "updateFavoriteStickers" | "updateRecentStickers" => {
                // 收藏 / 最近在别处变了：只失效，面板开着时按需重拉。
                self.emoji_media_invalidate_sticker_sources();
            }
            "updateInstalledStickerSets" => {
                // 只关心自定义 emoji 合集（regular 贴纸目录自己那条 update 还在别处处理）。
                let custom = update
                    .pointer("/sticker_type/@type")
                    .and_then(Value::as_str)
                    == Some("stickerTypeCustomEmoji");
                if custom {
                    self.emoji_media_invalidate_custom_sets();
                }
            }
            "updateTrendingStickerSets" => {
                let custom = update
                    .pointer("/sticker_type/@type")
                    .and_then(Value::as_str)
                    == Some("stickerTypeCustomEmoji");
                if custom {
                    self.emoji_media_invalidate_trending_sets();
                }
            }
            "emojiKeywords" => {
                self.note_emoji_search_keywords(&extra, &update);
            }
            "updateMessageReaction" => {
                self.apply_message_reaction_update(&update);
            }
            "updateMessageReactions" => {
                // 匿名回应（频道 / 关闭「显示回应者」的群）里 TDLib 推的是整份
                // `messageReactions.reactions` 列表，不是逐条的 updateMessageReaction：
                // 界面要切走再切回来（重新 getChatHistory）才看得到新回应。
                self.apply_message_reactions_update(&update);
            }
            "updateNewMessage" => {
                if let Some(message) = update.get("message") {
                    // 评论线程开着时，讨论组里属于本线程的新评论直接进线程列表
                    // （分支）：否则别人发的评论要退出重进才看得到。
                    if self.thread_on_new_message(message) {
                        return;
                    }
                    let chat_id = message
                        .get("chat_id")
                        .and_then(crate::store::models::int_of);
                    // 私聊 AI 接管：记录最近对话 / 排队延迟回复（设置里没开就什么也不做）。
                    if let Some(chat_id) = chat_id {
                        if let Some(title) = self.chats.get(chat_id).map(|chat| chat.title.clone()) {
                            let message_id = message
                                .get("id")
                                .and_then(crate::store::models::int_of)
                                .unwrap_or(0);
                            let outgoing = message
                                .get("is_outgoing")
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            let date = message
                                .get("date")
                                .and_then(crate::store::models::int_of)
                                .unwrap_or(0);
                            let text = message
                                .pointer("/content/text/text")
                                .or_else(|| message.pointer("/content/caption/text"))
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            let cfg = crate::ai::takeover::Config::from_extra(&self.settings.ai_extra);
                            let now = self.clock;
                            self.ai_takeover_on_message(
                                &cfg, &title, chat_id, message_id, outgoing, date, text, now,
                            );
                        }
                    }
                    if chat_id == self.selected_chat {
                        // 引用跳转后当前窗口可能停在历史中间：此时把最新消息直接
                        // 塞进来会在中间留一段缺口（看起来就是消息消失）。只有
                        // 窗口已经贴到会话末尾时才追加；否则等滚到底部向新方向补页。
                        if !self.history.has_more_newer {
                            let title = chat_id
                                .and_then(|id| self.chat_by_id(id))
                                .map(|chat| chat.title.clone())
                                .unwrap_or_default();
                            let view =
                                message_from_json_with_chat_title(message, &self.users, Some(title.as_str()));
                            let mut view = view;
                            view.generated_content_unread = true;
                            let id = view.id;
                            self.push_message(view);
                            self.history.newest = self
                                .messages
                                .iter()
                                .map(|message| message.id)
                                .max()
                                .unwrap_or(id);
                        }
                    }
                }
            }
            "updateSpeechRecognitionTrial" => {
                // 免费转文字额度：入口门控 + 用掉一次后提示剩余。
                self.note_speech_trial(&update);
            }
            "updateMessageContent" => {
                // 骰子从 initial_state 变成 final_state 走这条更新；只换 content，
                // 不重建整条消息，避免已有的发送状态 / 头像 / 引用信息丢失。
                let chat_id = update.get("chat_id").and_then(Value::as_i64);
                let message_id = update.get("message_id").and_then(Value::as_i64);
                if chat_id == self.selected_chat {
                    if let (Some(message_id), Some(content)) = (
                        message_id,
                        update.get("new_content").filter(|content| !content.is_null()),
                    ) {
                        if let Some(view) =
                            self.messages.iter_mut().find(|view| view.id == message_id)
                        {
                            view.content = crate::store::message::content_from_json(content);
                            view.text = crate::store::models::content_text(content);
                        }
                        // 语音 / 圆视频的识别结果随内容推回来（recognizeSpeech 只回 Ok）。
                        self.note_speech_recognition(message_id, content);
                    }
                }
                // 评论线程：讨论组里的评论被编辑（别人在别的客户端改字）也要当场刷新。
                if let (Some(chat_id), Some(message_id), Some(content)) = (
                    chat_id,
                    message_id,
                    update.get("new_content").filter(|content| !content.is_null()),
                ) {
                    self.apply_content_to_thread(chat_id, message_id, content);
                }
            }
            "updateMessageEdited" => {
                // TDLib 语义：编辑后的正文走单独的 updateMessageContent（已有处理），
                // 这条 update 只带 edit_date / reply_markup，用来刷新「已编辑」标记与
                // 内联键盘。
                let chat_id = update.get("chat_id").and_then(Value::as_i64);
                let Some(message_id) = update.get("message_id").and_then(Value::as_i64) else {
                    return;
                };
                let edit_date = update.get("edit_date").and_then(Value::as_i64).unwrap_or(0);
                if chat_id == self.selected_chat {
                    if let Some(view) = self.messages.iter_mut().find(|view| view.id == message_id) {
                        crate::store::message::apply_message_edited(
                            view,
                            edit_date,
                            update.get("reply_markup"),
                        );
                    }
                    // 置顶栏是同一批消息的另一份快照。
                    if let Some(view) = self
                        .pinned
                        .messages
                        .iter_mut()
                        .find(|view| view.id == message_id)
                    {
                        crate::store::message::apply_message_edited(
                            view,
                            edit_date,
                            update.get("reply_markup"),
                        );
                    }
                }
                // 评论线程：讨论组里的评论被编辑。
                if let Some(chat_id) = chat_id {
                    self.apply_edited_to_thread(chat_id, message_id, edit_date, &update);
                }
            }
            "updateMessageIsPinned" => {
                // 有人置顶 / 取消置顶：数量与列表都要重拉（多置顶群聊里别人刚置顶的
                if let Some(chat_id) = crate::store::models::int_field(&update, "chat_id") {
                    self.on_message_is_pinned(chat_id);
                }
            }
            "updateMessageSendSucceeded" => {
                // 本地临时消息（负 id）替换成服务端最终消息，避免同一条消息出现两次
                if let Some(message) = update.get("message") {
                    let chat_id = message
                        .get("chat_id")
                        .and_then(crate::store::models::int_of);
                    if chat_id != self.selected_chat {
                        return;
                    }
                    let title = chat_id
                        .and_then(|id| self.chat_by_id(id))
                        .map(|chat| chat.title.clone())
                        .unwrap_or_default();
                    let mut view = message_from_json_with_chat_title(message, &self.users, Some(title.as_str()));
                    view.generated_content_unread = true;
                    let old_id = update
                        .get("old_message_id")
                        .and_then(crate::store::models::int_of)
                        .unwrap_or(0);
                    if let Some(existing) = self.messages.iter_mut().find(|item| item.id == old_id)
                    {
                        Self::keep_resolved_reply(existing, &mut view);
                        *existing = view;
                        self.messages.sort_by_key(|item| item.id);
                    } else if view.id != 0
                        && update
                            .pointer("/message/chat_id")
                            .and_then(crate::store::models::int_of)
                            == self.selected_chat
                        && !self.history.has_more_newer
                    {
                        self.push_message(view);
                    }
                }
            }
            "updateMessageSendFailed" => {
                // update.message 是失败后的新消息（带 messageSendingStateFailed），必须用它
                // retain 掉等于发送失败后消息凭空消失。
                let failure = message_send_failure_from_json(&update);
                // 失败提示只对当前打开的会话弹：别的会话的后台发送失败不该打扰用户，
                // 当前消息流里也只有当前会话的临时消息。
                if failure.chat_id != self.selected_chat {
                    return;
                }
                let error_text = failure
                    .error_message
                    .clone()
                    .unwrap_or_else(|| "发送失败".to_owned());
                let Some(old_id) = failure.old_message_id else {
                    crate::ui::components::toast::error(error_text);
                    return;
                };
                let Some(failed) = update.get("message") else {
                    // 极旧封装可能不带 message：至少不删原消息，只提示失败。
                    crate::ui::components::toast::error(error_text);
                    return;
                };
                let title = failure
                    .chat_id
                    .and_then(|id| self.chat_by_id(id))
                    .map(|chat| chat.title.clone())
                    .unwrap_or_default();
                let mut view =
                    message_from_json_with_chat_title(failed, &self.users, Some(title.as_str()));
                // 声明层 / JSON 兼容路径 都没认出 sending_state 时也不能把失败消息画成已发送。
                if view.sending != crate::store::message::SendingState::Failed {
                    view.sending = crate::store::message::SendingState::Failed;
                }
                if let Some(existing) = self.messages.iter_mut().find(|item| item.id == old_id) {
                    Self::keep_resolved_reply(existing, &mut view);
                    *existing = view;
                    self.messages.sort_by_key(|item| item.id);
                } else if view.id != 0 && !self.history.has_more_newer {
                    // 临时消息已不在当前窗口（例如期间重开过会话）：失败消息按新 id 补进
                    // 列表，不能丢；停在历史中间时不插，避免出现窗口外缺口。
                    self.push_message(view);
                }
                crate::ui::components::toast::error(error_text);
            }
            "message" if extra.starts_with("pinned_latest:") => {
                // getChatPinnedMessage 的返回值：当前会话最新一条置顶消息。
                if let Some((chat_id, generation)) = extra
                    .strip_prefix("pinned_latest:")
                    .and_then(|rest| rest.split_once(':'))
                {
                    if let (Ok(chat_id), Ok(generation)) =
                        (chat_id.parse::<i64>(), generation.parse::<u64>())
                    {
                        self.on_pinned_latest(chat_id, generation, &update);
                    }
                }
            }
            "message" if extra.starts_with("reply_preview:") => {
                // getRepliedMessage 的返回值：补全当前页之外的引用目标。
                let parts: Vec<&str> = extra.split(':').collect();
                if let (Some(chat_id), Some(target_id)) = (
                    parts.get(1).and_then(|id| id.parse::<i64>().ok()),
                    parts.get(2).and_then(|id| id.parse::<i64>().ok()),
                ) {
                    self.on_reply_preview(chat_id, target_id, &update);
                }
            }
            "richMessage" if extra.starts_with("rich_full:") => {
                let parts: Vec<&str> = extra.split(':').collect();
                if let (Some(chat_id), Some(message_id)) = (
                    parts.get(1).and_then(|id| id.parse::<i64>().ok()),
                    parts.get(2).and_then(|id| id.parse::<i64>().ok()),
                ) {
                    self.on_full_rich_message(chat_id, message_id, &update);
                }
            }
            "messages" => {
                // 切会话 / 重新打开会话后旧请求才返回时不要污染当前窗口。
                let history_reply = parse_history_extra(&extra);
                if extra.starts_with("chat_history:") && history_reply.is_none() {
                    return;
                }
                if history_reply
                    .map(|(id, generation, _, _)| {
                        self.selected_chat != Some(id) || generation != self.history.generation
                    })
                    .unwrap_or(false)
                {
                    return;
                }
                // 置底 / 未读边界：整窗切片替换。
                if extra.starts_with("slice_jump:") {
                    let Some((chat_id, generation, kind, attempt)) =
                        parse_slice_jump_extra(&extra)
                    else {
                        return;
                    };
                    if self.selected_chat != Some(chat_id)
                        || generation != self.history.generation
                    {
                        return;
                    }
                    let Some(pending) = self.history.slice_jump else {
                        return;
                    };
                    if pending.kind != kind || pending.attempt_id != attempt {
                        return;
                    }
                    self.history.slice_jump = None;
                    let chat_title = self
                        .chat_by_id(chat_id)
                        .map(|chat| chat.title.clone())
                        .unwrap_or_default();
                    let views: Vec<MessageView> = update
                        .get("messages")
                        .and_then(Value::as_array)
                        .map(|list| {
                            list.iter()
                                .map(|m| {
                                    message_from_json_with_chat_title(
                                        m,
                                        &self.users,
                                        Some(chat_title.as_str()),
                                    )
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    self.on_slice_jump_response(kind, pending.anchor_id, views);
                    return;
                }
                // 引用跳转补页：整段替换窗口
                // 不 merge 出中间缺口。
                if extra.starts_with("reply_slice:") {
                    let Some((chat_id, generation, _)) = parse_reply_slice_extra(&extra) else {
                        return;
                    };
                    if self.selected_chat != Some(chat_id)
                        || generation != self.history.generation
                    {
                        return;
                    }
                    let chat_title = self
                        .chat_by_id(chat_id)
                        .map(|chat| chat.title.clone())
                        .unwrap_or_default();
                    let views: Vec<MessageView> = update
                        .get("messages")
                        .and_then(Value::as_array)
                        .map(|list| {
                            list.iter()
                                .map(|m| {
                                    message_from_json_with_chat_title(m, &self.users, Some(chat_title.as_str()))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    self.replace_with_message_slice(views);
                    return;
                }
                if let Some(list) = update.get("messages").and_then(Value::as_array) {
                    let chat_title = history_reply
                        .and_then(|(id, _, _, _)| self.chat_by_id(id))
                        .map(|chat| chat.title.clone())
                        .unwrap_or_default();
                    let views: Vec<MessageView> = list
                        .iter()
                        .map(|m| message_from_json_with_chat_title(m, &self.users, Some(chat_title.as_str())))
                        .collect();
                    self.merge_messages(views);
                    // 只有「最新一次请求」的响应才推进分页；更早请求的迟到响应只合并数据。
                    match history_reply {
                        Some((_, _, direction, attempt))
                            if attempt == self.history.attempt_id =>
                        {
                            self.on_history_page(direction, list.len());
                        }
                        Some(_) => {
                            if std::env::var_os("TD_DEBUG_MSG").is_some() {
                                eprintln!("[msg] stale page attempt ignored (merged only)");
                            }
                        }
                        None => {
                            // 没有 @extra 的历史响应（其它 sources 的 messages）：只合并。
                        }
                    }
                } else {
                    self.messages_loaded = true;
                    self.history.pending = false;
                    self.history.attempts = 0;
                }
            }
            "forumTopics" => {
                // getForumTopics 回包：话题列表首屏 / 下一页。
                if let Some(rest) = extra.strip_prefix("topics_list:") {
                    if let Some((chat_id, generation)) = rest.split_once(':') {
                        if let (Ok(chat_id), Ok(generation)) = (chat_id.parse::<i64>(), generation.parse::<u64>()) {
                            self.on_forum_topics(chat_id, generation, &update);
                        }
                    }
                }
            }
            "forumTopic" | "directMessagesChatTopic" => {
                // getForumTopic / getDirectMessagesChatTopic 回包：并进列表 + 刷新详情页头部。
                if let Some(rest) = extra.strip_prefix("topic_info:") {
                    if let Some(chat_id) = rest
                        .split(':')
                        .next()
                        .and_then(|id| id.parse::<i64>().ok())
                    {
                        self.on_topic_info(chat_id, &update);
                    }
                }
            }
            "updateForumTopic" => self.on_update_forum_topic(&update),
            "updateForumTopicInfo" => self.on_update_forum_topic_info(&update),
            "updateDirectMessagesChatTopic" => self.on_update_direct_messages_topic(&update),
            "updateDeleteMessages" => {
                // 讨论组的删除被整个忽略，删掉的评论还挂在线程页上）。
                if self.thread_on_delete_messages(&update) {
                    return;
                }
                // 消息 id 只在会话内唯一：别的会话（或别的账户）的删除不能按 id
                // 误删当前消息流里的同号消息。
                let deleted = deleted_messages_from_json(&update);
                if deleted.chat_id != self.selected_chat {
                    return;
                }
                // 只处理 `!FromCache`。`from_cache` 是 TDLib 自己把消息从本地缓存里
                // 丢掉，不是消息真的没了；删掉会让它「过一会儿消失、重进又回来」。
                if deleted.from_cache {
                    return;
                }
                if let Some(ids) = deleted.message_ids {
                    let removed: HashSet<i64> = ids.into_iter().collect();
                    self.messages
                        .retain(|message| !removed.contains(&message.id));
                }
            }
            "updateChatFolders" => {
                // 真实模式分组栏唯一数据源：TDLib 下发用户自建聊天文件夹。
                // 没建文件夹时 chat_folders 为空 → 只有「全部」一个标签，分组栏隐藏。
                self.chat_folders = update
                    .get("chat_folders")
                    .and_then(Value::as_array)
                    .map(|folders| {
                        folders
                            .iter()
                            .filter_map(crate::store::models::td_folder_from_json)
                            .collect()
                    })
                    .unwrap_or_default();
                self.main_list_position = update
                    .get("main_chat_list_position")
                    .and_then(Value::as_i64)
                    .unwrap_or(-1) as i32;
                self.rebuild_folder_tabs();
                if trace_enabled() {
                    let names: Vec<&str> = self
                        .chat_folders
                        .iter()
                        .map(|folder| folder.name.as_str())
                        .collect();
                    eprintln!(
                        "[folders] {} 个聊天文件夹 {:?} main_pos={}",
                        self.chat_folders.len(),
                        names,
                        self.main_list_position
                    );
                }
            }
            "updateChatLastMessage"
            | "updateNewChat"
            | "updateChatTitle"
            // 群组 / 频道换头像：ChatStore 里早就有 updateChatPhoto 分支，
            // 但分发列表漏了它，导致群头像永远停在第一次拿到的图。
            | "updateChatPhoto"
            | "updateChatUnreadCount"
            | "updateChatReadInbox"
            | "updateChatReadOutbox"
            | "updateChatIsMarkedAsUnread"
            | "updateChatViewAsTopics"
            | "updateChatNotificationSettings"
            | "updateChatMessageSender"
            | "updateChatBlockList"
            | "updateChatActionBar"
            | "updateChatPosition"
            | "updateChatOrder" => {
                if kind == "updateNewChat" {
                    // 新会话（含 getChats 同步出来的频道 / 群）的发送权限一起入缓存。
                    if let Some(chat) = update.get("chat") {
                        if let Some(id) = crate::store::models::int_field(chat, "id") {
                            let can_send = chat
                                .pointer("/permissions/can_send_basic_messages")
                                .and_then(Value::as_bool)
                                .unwrap_or(true);
                            self.membership.set_chat_can_send(id, can_send);
                            let can_invite = chat
                                .pointer("/permissions/can_invite_users")
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            self.membership
                                .set_chat_can_invite_users(id, can_invite);
                        }
                    }
                }
                let applied = self.chats.apply(&update, &self.users);
                // 首屏加载态：会话开始进入列表就撤掉指示器（不管后面还有没有补页，
                // 列表已经不是空的了）。
                if applied && kind == "updateNewChat" {
                    self.chat_list_loading = false;
                }
                // 候选频道 / 个人频道卡片的标题与头像要跟着改（响应式 chat 对象）。
                // 只有改标题 / 换头像 / 新会话才需要重算，位置 / 未读这类高频 update 不碰。
                if applied
                    && matches!(
                        kind.as_str(),
                        "updateNewChat" | "updateChatTitle" | "updateChatPhoto"
                    )
                {
                    if let Some(chat_id) =
                        crate::store::models::int_field(&update, "chat_id").or_else(|| {
                            update
                                .pointer("/chat/id")
                                .and_then(Value::as_i64)
                        })
                    {
                        self.refresh_personal_chat_candidate(chat_id);
                    }
                }
                // 有新会话进来 = 分页有进展：重置「连续没进展」计数。
                if kind == "updateNewChat" {
                    self.chat_list_pages = 0;
                }
                if !self.mock {
                    // 归档计数在 ChatStore 里随索引增量维护（O(1)，不再是每帧全表扫描）；
                    // 只在真变化时写回，避免同步期每条 update 都动一次 UI 快照。
                    let count = self.chats.archived_count() as i32;
                    if count != self.archive_count {
                        self.archive_count = count;
                    }
                }
                if !self.messages.is_empty()
                    && matches!(
                        kind.as_str(),
                        "updateNewChat" | "updateChatTitle" | "updateChatPhoto"
                    )
                {
                    self.rebuild_message_senders();
                }
            }
            "receivedGifts" => {
                // 资料页礼物：getReceivedGifts 回包。
                if let Some(rest) = extra.strip_prefix("profile_gifts:") {
                    let owner_key = rest.split(':').next().unwrap_or_default();
                    self.on_profile_gifts(owner_key, &update);
                }
            }
            "giftCollections" => {
                // 资料页礼物收藏夹：getGiftCollections 回包。
                if let Some(owner_key) = extra.strip_prefix("profile_gift_collections:") {
                    self.on_profile_gift_collections(owner_key, &update);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: i64, date: i64) -> Value {
        json!({
            "@type": "message",
            "id": id,
            "chat_id": 1,
            "date": date,
            "is_outgoing": false,
            "sender_id": { "@type": "messageSenderUser", "user_id": 7 },
            "content": {
                "@type": "messageText",
                "text": { "@type": "formattedText", "text": format!("m{id}"), "entities": [] }
            }
        })
    }

    fn ids(app: &App) -> Vec<i64> {
        app.messages.iter().map(|message| message.id).collect()
    }

    /// `searchChatMessages` 的回包类型是 `foundChatMessages`：置顶完整列表必须能进来。
    /// `getChatPinnedMessage` 拿回来的最新一条。
    #[test]
    fn pinned_list_response_is_read_from_found_chat_messages() {
        let mut app = App::new_headless();
        app.mock = false;
        app.selected_chat = Some(1);
        app.pinned.chat = Some(1);
        app.pinned.generation = 3;
        app.pinned.loading = true;

        app.handle_update(json!({
            "@type": "foundChatMessages",
            "@extra": "pinned_all:1:3",
            "total_count": 2,
            "next_from_message_id": 0,
            "messages": [message(10, 1), message(11, 2)]
        }));

        assert_eq!(app.pinned.messages.len(), 2, "完整置顶列表要收进置顶页");
        assert_eq!(app.pinned.messages[1].id, 11);
        assert_eq!(app.pinned.total_count, 2);
        assert!(!app.pinned.loading);
    }

    #[test]
    fn stale_history_generation_is_dropped() {
        let mut app = App::new_headless();
        app.selected_chat = Some(1);
        app.history = HistoryPaging {
            anchor: 0,
            has_more: true,
            pending: true,
            attempt_id: 9,
            generation: 5,
            ..HistoryPaging::default()
        };

        app.handle_update(json!({
            "@type": "messages",
            "@extra": "chat_history:1:5:o:9",
            "messages": [message(100, 10)]
        }));
        assert_eq!(ids(&app), vec![100]);

        // 上一轮打开会话的迟到响应：generation 已过期，不能并进当前窗口。
        app.handle_update(json!({
            "@type": "messages",
            "@extra": "chat_history:1:4:o:10",
            "messages": [message(50, 5)]
        }));
        assert_eq!(ids(&app), vec![100]);
    }

    #[test]
    fn reply_slice_replaces_instead_of_merging_gap() {
        let mut app = App::new_headless();
        app.selected_chat = Some(1);
        app.history = HistoryPaging {
            generation: 5,
            attempt_id: 3,
            ..HistoryPaging::default()
        };
        app.messages = vec![MessageView {
            id: 500,
            ..MessageView::default()
        }];

        app.handle_update(json!({
            "@type": "messages",
            "@extra": "reply_slice:1:5:90",
            "messages": [message(80, 8), message(90, 9), message(100, 10)]
        }));

        assert_eq!(ids(&app), vec![80, 90, 100]);
        assert_eq!(app.history.anchor, 80);
        assert_eq!(app.history.newest, 100);
        assert!(app.history.has_more);
        assert!(app.history.has_more_newer);
    }

    /// TDLib 的缓存淘汰不是「消息被删除」：缓存删除 / 非永久删除都不能把消息
    /// 从界面列表里拿掉，否则重新进入会话后又会加载回来，表现为消息时隐时现。
    #[test]
    fn cache_only_delete_keeps_messages() {
        let mut app = App::new_headless();
        app.selected_chat = Some(1);
        app.messages = vec![
            MessageView {
                id: 1,
                ..MessageView::default()
            },
            MessageView {
                id: 2,
                ..MessageView::default()
            },
        ];

        app.handle_update(json!({
            "@type": "updateDeleteMessages",
            "chat_id": 1,
            "message_ids": [1],
            "is_permanent": false,
            "from_cache": true
        }));
        assert_eq!(ids(&app), vec![1, 2]);

        // 别的会话的同号消息删除：不能误删当前会话。
        app.handle_update(json!({
            "@type": "updateDeleteMessages",
            "chat_id": 2,
            "message_ids": [1],
            "is_permanent": true,
            "from_cache": false
        }));
        assert_eq!(ids(&app), vec![1, 2]);

        app.handle_update(json!({
            "@type": "updateDeleteMessages",
            "chat_id": 1,
            "message_ids": [1],
            "is_permanent": true,
            "from_cache": false
        }));
        assert_eq!(ids(&app), vec![2]);
    }

    /// 别的客户端点了回应：本端收到 `updateMessageInteractionInfo` 就要原地刷新，
    /// 不能等切走再切回（重新 getChatHistory）才看到。
    #[test]
    fn interaction_update_refreshes_open_message_reactions() {
        let mut app = App::new_headless();
        app.selected_chat = Some(1);
        app.messages = vec![MessageView {
            id: 42,
            reactions: Vec::new(),
            ..MessageView::default()
        }];

        app.handle_update(json!({
            "@type": "updateMessageInteractionInfo",
            "chat_id": 1,
            "message_id": 42,
            "interaction_info": {
                "view_count": 12,
                "reactions": {
                    "reactions": [
                        {
                            "type": { "@type": "reactionTypeEmoji", "emoji": "🔥" },
                            "total_count": 2,
                            "is_chosen": false,
                            "recent_sender_ids": []
                        }
                    ],
                    "are_tags": false
                }
            }
        }));
        assert_eq!(app.messages[0].reactions.len(), 1, "回应要当场出现");
        assert_eq!(app.messages[0].reactions[0].emoji, "🔥");
        assert_eq!(app.messages[0].reactions[0].count, 2);
        assert_eq!(app.messages[0].views, 12);

        // 别的会话的同号消息：不能串进来。
        app.handle_update(json!({
            "@type": "updateMessageInteractionInfo",
            "chat_id": 2,
            "message_id": 42,
            "interaction_info": { "view_count": 99, "reactions": null }
        }));
        assert_eq!(app.messages[0].views, 12);
        assert_eq!(app.messages[0].reactions.len(), 1);
    }

    /// 匿名回应：只走整份 `updateMessageReactions`，同样要当场刷新。
    #[test]
    fn update_message_reactions_replaces_open_message_reactions() {
        let mut app = App::new_headless();
        app.selected_chat = Some(1);
        app.messages = vec![MessageView {
            id: 42,
            ..MessageView::default()
        }];
        app.handle_update(json!({
            "@type": "updateMessageReactions",
            "chat_id": 1,
            "message_id": 42,
            "date": 1_700_000_000,
            "reactions": [
                {
                    "type": { "@type": "reactionTypeEmoji", "emoji": "👍" },
                    "total_count": 5,
                    "is_chosen": true,
                    "recent_sender_ids": []
                }
            ]
        }));
        assert_eq!(app.messages[0].reactions.len(), 1);
        assert_eq!(app.messages[0].reactions[0].count, 5);
        assert!(app.messages[0].reactions[0].chosen);
    }

    /// updateMessageEdited：只改编辑标记 / 内联键盘（正文走 updateMessageContent），
    /// 且只作用于当前会话里加载过的消息。
    #[test]
    fn update_message_edited_marks_only_selected_chat_message() {
        let mut app = App::new_headless();
        app.selected_chat = Some(1);
        app.messages = vec![MessageView {
            id: 42,
            ..MessageView::default()
        }];
        app.handle_update(json!({
            "@type": "updateMessageEdited",
            "chat_id": 2,
            "message_id": 42,
            "edit_date": 1_700_000_010,
            "reply_markup": null
        }));
        assert!(!app.messages[0].edited);
        app.handle_update(json!({
            "@type": "updateMessageEdited",
            "chat_id": 1,
            "message_id": 42,
            "edit_date": 1_700_000_010,
            "reply_markup": null
        }));
        assert!(app.messages[0].edited);
    }

    /// TDLib 的在线 / 离线变化只走 updateUserStatus：会话列表在线点与状态文案要跟着刷新。
    #[test]
    fn update_user_status_refreshes_chat_presence() {
        let mut app = App::new_headless();
        let mut user = crate::store::models::UserInfo::from_json(&json!({
            "id": 7,
            "first_name": "Alice",
            "type": { "@type": "userTypeRegular" },
            "status": { "@type": "userStatusRecently", "by_my_privacy_settings": false }
        }))
        .expect("user");
        user.online = false;
        app.users.insert(7, user);
        app.chats.insert(crate::store::models::ChatItem {
            id: 1,
            title: "Alice".to_owned(),
            user_id: Some(7),
            kind: crate::store::models::ChatKind::Private,
            ..Default::default()
        });
        assert!(!app.chats.get(1).expect("chat").online);

        app.handle_update(json!({
            "@type": "updateUserStatus",
            "user_id": 7,
            "status": { "@type": "userStatusOnline", "expires": 1_700_000_000 }
        }));
        assert!(app.users.get(&7).expect("user").online);
        assert!(app.chats.get(1).expect("chat").online);
        assert_eq!(
            app.chats.get(1).expect("chat").status_text,
            crate::i18n::tr("Online", "在线")
        );

        app.handle_update(json!({
            "@type": "updateUserStatus",
            "user_id": 7,
            "status": { "@type": "userStatusOffline", "was_online": 1_700_000_000 }
        }));
        assert!(!app.users.get(&7).expect("user").online);
        assert_eq!(
            app.users.get(&7).expect("user").last_seen,
            Some(1_700_000_000)
        );
        assert!(!app.chats.get(1).expect("chat").online);
    }

    /// 发送失败必须用 update.message（失败后的新消息）替换本地临时消息并保留正文，
    /// 不能把消息从列表里删掉。
    #[test]
    fn send_failed_replaces_local_message_with_failed_copy() {
        let mut app = App::new_headless();
        app.selected_chat = Some(1);
        app.messages = vec![MessageView {
            id: -42,
            text: "hello".to_owned(),
            ..MessageView::default()
        }];
        app.handle_update(json!({
            "@type": "updateMessageSendFailed",
            "message": {
                "@type": "message",
                "id": 1000,
                "chat_id": 1,
                "date": 10,
                "is_outgoing": true,
                "sender_id": { "@type": "messageSenderUser", "user_id": 7 },
                "sending_state": {
                    "@type": "messageSendingStateFailed",
                    "error": { "@type": "error", "code": 400, "message": "CHAT_WRITE_FORBIDDEN" },
                    "can_retry": true,
                    "need_another_sender": false,
                    "need_another_reply_quote": false,
                    "retry_after": 0.0
                },
                "content": {
                    "@type": "messageText",
                    "text": { "@type": "formattedText", "text": "hello", "entities": [] }
                }
            },
            "old_message_id": -42,
            "error": { "@type": "error", "code": 400, "message": "CHAT_WRITE_FORBIDDEN" }
        }));
        assert_eq!(
            ids(&app),
            vec![1000],
            "失败消息必须替换临时消息并留在列表里"
        );
        let view = &app.messages[0];
        assert_eq!(view.text, "hello");
        assert_eq!(view.sending, crate::store::message::SendingState::Failed);
    }

    /// 别的会话发送失败：当前会话的消息列表不受影响（也不弹全局 toast）。
    #[test]
    fn send_failed_for_other_chat_keeps_current_messages() {
        let mut app = App::new_headless();
        app.selected_chat = Some(1);
        app.messages = vec![MessageView {
            id: -42,
            ..MessageView::default()
        }];
        app.handle_update(json!({
            "@type": "updateMessageSendFailed",
            "message": {
                "@type": "message",
                "id": 1000,
                "chat_id": 2,
                "date": 10,
                "is_outgoing": true,
                "sender_id": { "@type": "messageSenderUser", "user_id": 7 },
                "sending_state": {
                    "@type": "messageSendingStateFailed",
                    "error": { "@type": "error", "code": 400, "message": "X" },
                    "can_retry": false,
                    "need_another_sender": false,
                    "need_another_reply_quote": false,
                    "retry_after": 0.0
                },
                "content": {
                    "@type": "messageText",
                    "text": { "@type": "formattedText", "text": "hi", "entities": [] }
                }
            },
            "old_message_id": -42,
            "error": { "@type": "error", "code": 400, "message": "X" }
        }));
        assert_eq!(ids(&app), vec![-42]);
    }

    /// 连接状态 JSON 映射（含未知 / 缺失 state 的兜底）。
    #[test]
    fn connection_state_mapping_matches_json_implementation() {
        for (state, expected) in [
            ("connectionStateReady", ConnectionState::Ready),
            ("connectionStateConnecting", ConnectionState::Connecting),
            (
                "connectionStateConnectingToProxy",
                ConnectionState::ConnectingToProxy,
            ),
            ("connectionStateUpdating", ConnectionState::Updating),
            (
                "connectionStateWaitingForNetwork",
                ConnectionState::WaitingForNetwork,
            ),
            ("connectionStateNone", ConnectionState::Connecting),
        ] {
            let update = json!({
                "@type": "updateConnectionState",
                "state": {"@type": state}
            });
            assert_eq!(connection_state_from_json(&update), expected);
        }
        // 缺 state 时按 Connecting 处理。
        assert_eq!(
            connection_state_from_json(&json!({"@type": "updateConnectionState"})),
            ConnectionState::Connecting
        );
    }

    /// Stars 余额读 star_amount.star_count。
    #[test]
    fn star_balance_reads_star_amount() {
        let update = json!({
            "@type": "starTransactions",
            "star_amount": {"@type": "starAmount", "star_count": 42, "nanostar_count": 0},
            "transactions": [],
            "next_offset": ""
        });
        assert_eq!(star_balance_from_json(&update), Some(42));
    }

    /// 标量内核（邮箱匹配串 / custom emoji id）与JSON 兼容路径语义一致。
    #[test]
    fn scalar_kernels_match_legacy_semantics() {
        let email = json!({
            "@type": "emailAddressAuthenticationCodeInfo",
            "email_address_pattern": "a***@b.com",
            "length": 5
        });
        assert_eq!(
            recovery_email_pattern_from_json(&email),
            "a***@b.com".to_owned()
        );

        let emoji = json!({
            "@type": "emojiStatusCustomEmojis",
            "custom_emoji_ids": [7, 0, "8"]
        });
        assert_eq!(emoji_status_custom_ids_from_json(&emoji), vec![7, 8]);
    }

    /// 秘密聊天底栏状态：`updateSecretChat` 先于会话到达时缓存，会话落地后回填；
    /// Ready 之后状态条消失（照常画输入条）。
    #[test]
    fn secret_chat_update_backfills_state_and_clears_notice_on_ready() {
        use crate::app::ui_messages::secret_chat_notice;
        use crate::store::models::{ChatKind, SecretChatState};

        let mut app = App::new_headless();
        // TDLib 保证这条推送先到：此时还没有 chat id 可以对号，只能按 secret chat id 缓存。
        app.handle_update(json!({
            "@type": "updateSecretChat",
            "secret_chat": {
                "@type": "secretChat",
                "id": 777,
                "user_id": 42,
                "is_outbound": true,
                "state": { "@type": "secretChatStatePending" },
                "key_hash": ""
            }
        }));
        app.handle_update(json!({
            "@type": "updateNewChat",
            "chat": {
                "@type": "chat",
                "id": 4242,
                "title": "Secret · 阿哲",
                "type": { "@type": "chatTypeSecret", "secret_chat_id": 777, "user_id": 42 },
                "positions": []
            }
        }));
        let item = app.chats.get(4242).expect("secret chat");
        assert_eq!(item.kind, ChatKind::Secret);
        assert_eq!(item.secret_chat_state, SecretChatState::Pending);
        assert!(item.secret_chat_is_outbound);
        let notice = secret_chat_notice(
            item.kind,
            item.secret_chat_state,
            item.secret_chat_is_outbound,
            "阿哲",
        )
        .expect("Pending 要有底栏状态条");
        assert!(
            notice.contains("阿哲"),
            "AwaitingEncryption 要填对方名字：{notice}"
        );

        // Ready：输入条恢复，状态条消失。
        app.handle_update(json!({
            "@type": "updateSecretChat",
            "secret_chat": {
                "@type": "secretChat",
                "id": 777,
                "user_id": 42,
                "is_outbound": true,
                "state": { "@type": "secretChatStateReady" },
                "key_hash": ""
            }
        }));
        let item = app.chats.get(4242).expect("secret chat");
        assert_eq!(item.secret_chat_state, SecretChatState::Ready);
        assert!(
            secret_chat_notice(
                item.kind,
                item.secret_chat_state,
                item.secret_chat_is_outbound,
                "阿哲"
            )
            .is_none(),
            "Ready 不应再有状态条"
        );
    }

    /// `getSecretChat` 回包（资料页密钥卡）同样落状态；Closed 映射取消文案；
    /// 非秘密聊天不受影响（无状态条、状态保持未知）。
    #[test]
    fn secret_chat_profile_reply_updates_state_and_notice() {
        use crate::app::ui_messages::secret_chat_notice;
        use crate::store::models::{ChatItem, ChatKind, SecretChatState};

        let mut app = App::new_headless();
        app.chats.insert(ChatItem {
            id: 4242,
            title: "Secret · 阿哲".to_string(),
            kind: ChatKind::Secret,
            user_id: Some(42),
            secret_chat_id: Some(777),
            ..Default::default()
        });
        app.handle_update(json!({
            "@type": "secretChat",
            "@extra": "profile_secret_chat:42",
            "id": 777,
            "user_id": 42,
            "is_outbound": false,
            "state": { "@type": "secretChatStateClosed" },
            "key_hash": ""
        }));
        let item = app.chats.get(4242).expect("secret chat");
        assert_eq!(item.secret_chat_state, SecretChatState::Closed);
        assert!(!item.secret_chat_is_outbound);
        let closed = secret_chat_notice(
            item.kind,
            item.secret_chat_state,
            item.secret_chat_is_outbound,
            "阿哲",
        )
        .expect("Closed 要有底栏状态条");
        assert!(!closed.is_empty());

        // 普通私聊：未知状态 = 按可用处理，不画状态条。
        let private = ChatItem {
            id: 100,
            title: "Alice".to_string(),
            kind: ChatKind::Private,
            user_id: Some(7),
            ..Default::default()
        };
        assert_eq!(private.secret_chat_state, SecretChatState::None);
        assert!(secret_chat_notice(
            private.kind,
            private.secret_chat_state,
            private.secret_chat_is_outbound,
            "Alice"
        )
        .is_none());
    }

    /// Pending 的两句文案区分发起方。
    #[test]
    fn secret_chat_pending_notice_depends_on_outbound() {
        use crate::app::ui_messages::secret_chat_notice;
        use crate::store::models::{ChatKind, SecretChatState};

        let outbound = secret_chat_notice(ChatKind::Secret, SecretChatState::Pending, true, "阿哲")
            .expect("本人发起的 Pending 要有状态条");
        let inbound = secret_chat_notice(ChatKind::Secret, SecretChatState::Pending, false, "阿哲")
            .expect("对方发起的 Pending 要有状态条");
        assert_ne!(outbound, inbound, "两句官方文案不能相同");
        assert!(
            outbound.contains("阿哲"),
            "AwaitingEncryption 带名字：{outbound}"
        );
        assert!(
            !inbound.contains("阿哲"),
            "EncryptionProcessing 不带名字：{inbound}"
        );
        // Ready / 未知 / 非秘密聊天：没有状态条（照常画输入条）。
        for state in [SecretChatState::Ready, SecretChatState::None] {
            assert!(secret_chat_notice(ChatKind::Secret, state, false, "阿哲").is_none());
        }
        assert!(
            secret_chat_notice(ChatKind::Private, SecretChatState::Pending, true, "阿哲").is_none()
        );
    }

    /// `updateChatBlockList` 必须进 ChatStore：已屏蔽私聊底栏显示「取消屏蔽」胶囊，
    /// 解除屏蔽后恢复输入框。
    #[test]
    fn update_chat_block_list_switches_footer_pill() {
        use crate::ui::pages::message::membership_bar::{BarCenter, PillAction};

        let mut app = App::new_headless();
        app.handle_update(json!({
            "@type": "updateNewChat",
            "chat": {
                "id": 100,
                "title": "Alice",
                "type": { "@type": "chatTypePrivate", "user_id": 7 },
                "positions": [],
                "block_list": { "@type": "blockListMain" }
            }
        }));
        let item = app.chats.get(100).cloned().expect("chat");
        let bar = app.membership_bar_data(&item).expect("已屏蔽私聊应有底栏");
        assert!(matches!(
            bar.center,
            BarCenter::Action {
                action: PillAction::Unblock,
                ..
            }
        ));

        app.handle_update(json!({
            "@type": "updateChatBlockList",
            "chat_id": 100,
            "block_list": null
        }));
        let item = app.chats.get(100).cloned().expect("chat");
        assert!(!item.blocked);
        assert!(
            app.membership_bar_data(&item).is_none(),
            "解除屏蔽后应恢复输入框"
        );
    }
}
