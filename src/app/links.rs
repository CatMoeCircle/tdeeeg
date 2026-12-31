//! t.me / tg:// 内部链接的跳转。
//!
//! 1. 外部 http(s) 交给系统浏览器（`telegra.ph` 等即时预览链接优先在 Mini App 窗口打开）；
//! 2. Telegram 内部链接先发 TDLib `getInternalLinkType`，由 TDLib 判定链接类型；
//! 3. 按返回的 `internalLinkType*` 分派到 `searchPublicChat` / `getMessageLinkInfo` /
//!    `checkChatInviteLink` / `searchUserByPhoneNumber` 等请求；
//! 4. 这些请求的回包通过 `link:*` @extra 收敛（[App::handle_link_response]）。
//!
//! UI 侧（消息正文、资料页简介、内联键盘…）只调用 [App::open_link]，
//! 不直接发 TDLib 请求、也不判断 t.me / tg:// 的具体形态。

use super::*;
use crate::data::links;
use crate::tdlib::api::td_api as td;

/// 一次内部链接跳转在等待 TDLib 回包时保留的意图（key = 请求 @extra）。
#[derive(Debug, Clone)]
pub(crate) enum LinkRequest {
    /// searchPublicChat 之后：打开会话；profile = 打开资料页。
    OpenChat { profile: bool, draft: String },
    /// searchPublicChat 之后处理机器人 start 链接：`autostart` 由 TDLib 判定，
    /// 只有已与该机器人有会话记录（且未被屏蔽）时才为 true。
    BotStart {
        start_parameter: String,
        autostart: bool,
    },
    /// getMessageLinkInfo 之后：打开会话并跳到消息。
    Message,
    /// checkChatInviteLink 的原始邀请链接：尚未加入时用来展示确认弹窗。
    Invite { url: String },
    /// getInternalLinkType 的原始链接：解析失败时退回系统浏览器。
    Internal { url: String },
}

/// 机器人 start 链接打开的新会话：TDLib 要求先显示 START 按钮，按下后才发送启动消息。
#[derive(Debug, Clone)]
pub(crate) struct PendingBotStart {
    pub chat_id: i64,
    pub bot_user_id: i64,
    pub start_parameter: String,
}

/// `checkChatInviteLink` 返回、等待用户确认的私密群 / 频道邀请。
#[derive(Debug, Clone)]
pub(crate) struct PendingInviteJoin {
    pub url: String,
    pub title: String,
    pub description: String,
    pub member_count: i32,
    pub is_channel: bool,
    pub requires_approval: bool,
    pub photo: Option<crate::store::models::AvatarPhoto>,
    pub accent: u8,
}

impl PendingInviteJoin {
    fn from_info(url: String, info: &Value) -> Self {
        let title = info
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let description = info
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let member_count = crate::store::models::int_field(info, "member_count")
            .unwrap_or(0)
            .clamp(0, i64::from(i32::MAX)) as i32;
        let kind = info
            .pointer("/type/@type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let is_channel = kind == "inviteLinkChatTypeChannel";
        let requires_approval = info
            .get("creates_join_request")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let photo = info
            .get("photo")
            .filter(|photo| !photo.is_null())
            .and_then(|photo| crate::store::models::AvatarPhoto::from_profile_photo(photo, 160));
        let accent_id = crate::store::models::int_field(info, "accent_color_id").unwrap_or(-1);
        let accent = crate::store::models::avatar_accent_index(
            accent_id.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            -1,
            &title,
        );
        Self {
            url,
            title,
            description,
            member_count,
            is_channel,
            requires_approval,
            photo,
            accent,
        }
    }
}

impl App {
    /// UI 里点链接 / 点 @用户名 / 点隐藏用户实体的统一入口。
    pub(crate) fn open_link(&mut self, ctx: &egui::Context, raw: &str) {
        let target = raw.trim();
        if target.is_empty() {
            return;
        }
        // 隐藏用户实体 / 显式 tg://user?id=：直接按 user id 建私聊。
        if let Some(user_id) = parse_user_id_link(target) {
            self.link_open_private_chat(user_id, true);
            return;
        }
        // @用户名（TDLib textEntityTypeMention 的可见文本）。
        if let Some(username) = target.strip_prefix('@') {
            let username = username.trim();
            if !username.is_empty() {
                self.link_search_chat(username, String::new(), true);
            }
            return;
        }
        if target.starts_with("mailto:") || target.starts_with("tel:") {
            self.queue_open_external(target);
            return;
        }
        if links::is_telegram_link(target) {
            self.open_telegram_url(target);
            return;
        }
        if target.starts_with("http://")
            || target.starts_with("https://")
            || target.starts_with("www.")
        {
            let url = if target.starts_with("www.") {
                format!("https://{target}")
            } else {
                target.to_owned()
            };
            // telegra.ph 文章通常提供即时预览：优先复用 Mini App 的 WebView 窗口打开。
            if links::is_telegra_ph(&url) {
                let avatar_chat_id = self.context_chat_id_for_avatar();
                self.open_web_page_in_miniapp(&url, "", &url, avatar_chat_id);
                return;
            }
            self.queue_open_external(&url);
            return;
        }
        // 裸域名（github.com/x 等）。
        if target.contains('.') && !target.contains(char::is_whitespace) {
            let url = format!("https://{target}");
            if links::is_telegra_ph(&url) {
                let avatar_chat_id = self.context_chat_id_for_avatar();
                self.open_web_page_in_miniapp(&url, "", &url, avatar_chat_id);
                return;
            }
            self.queue_open_external(&url);
            return;
        }
        // 电话号码实体：复制到剪贴板（会打开「添加联系人」；本项目没有该弹窗）。
        if target.starts_with('+') || target.chars().all(|c| c.is_ascii_digit()) {
            ctx.copy_text(target.to_owned());
            crate::ui::components::toast::success(crate::i18n::tr(
                "TextCopied",
                "已复制文本到剪贴板",
            ));
        }
    }

    /// 打开 Telegram 内部链接：TDLib 解析链接类型后分派。
    fn open_telegram_url(&mut self, raw: &str) {
        let Some(url) = links::normalize(raw) else {
            return;
        };
        if !links::is_telegram_link(&url) {
            self.queue_open_external(&url);
            return;
        }
        let seq = self.next_link_seq();
        let extra = format!("link:internal:{seq}");
        self.link_requests
            .insert(extra.clone(), LinkRequest::Internal { url });
        self.queue.push(
            extra,
            Priority::High,
            td::get_internal_link_type(raw_url_of(raw)),
        );
    }

    fn next_link_seq(&mut self) -> u64 {
        self.link_seq = self.link_seq.wrapping_add(1);
        self.link_seq
    }

    /// 异步回包时拿不到 egui Context：先记下 URL，下一帧由 UI 桥接打开系统浏览器。
    pub(super) fn queue_open_external(&mut self, url: &str) {
        self.pending_open_url = Some(url.to_owned());
    }

    /// 按用户名查公开会话后打开（t.me/xxx、tg://resolve、@mention 共用）。
    fn link_search_chat(&mut self, username: &str, draft: String, profile: bool) {
        let seq = self.next_link_seq();
        let extra = format!("link:chat:{seq}");
        self.link_requests
            .insert(extra.clone(), LinkRequest::OpenChat { profile, draft });
        self.queue.push(
            extra,
            Priority::High,
            td::search_public_chat(username.to_owned()),
        );
    }

    /// 按 user id 建私聊（tg://user?id= / 隐藏用户名实体）。
    fn link_open_private_chat(&mut self, user_id: i64, profile: bool) {
        if user_id <= 0 {
            return;
        }
        let seq = self.next_link_seq();
        let extra = format!("link:private:{seq}");
        self.link_requests.insert(
            extra.clone(),
            LinkRequest::OpenChat {
                profile,
                draft: String::new(),
            },
        );
        self.queue.push(
            extra,
            Priority::High,
            td::create_private_chat(user_id, false),
        );
    }

    fn link_request_message(&mut self, url: &str) {
        let seq = self.next_link_seq();
        let extra = format!("link:message:{seq}");
        self.link_requests
            .insert(extra.clone(), LinkRequest::Message);
        self.queue.push(
            extra,
            Priority::High,
            td::get_message_link_info(url.to_owned()),
        );
    }

    fn link_check_invite(&mut self, invite_link: &str) {
        let seq = self.next_link_seq();
        let extra = format!("link:invite:{seq}");
        self.link_requests.insert(
            extra.clone(),
            LinkRequest::Invite {
                url: invite_link.to_owned(),
            },
        );
        self.queue.push(
            extra,
            Priority::High,
            td::check_chat_invite_link(invite_link.to_owned()),
        );
    }

    /// TDLib 回包统一入口；返回 true 表示这个 @extra 已被内部链接逻辑消费。
    pub(crate) fn handle_link_response(&mut self, extra: &str, update: &Value) -> bool {
        if !extra.starts_with("link:") {
            return false;
        }
        let kind = update
            .get("@type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if kind == "error" {
            let message = update
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let request = self.link_requests.remove(extra);
            // 内部链接类型解析失败（旧 TDLib / telegram.org 页面等）：退回系统浏览器。
            if let Some(LinkRequest::Internal { url }) = request {
                if url.starts_with("http://") || url.starts_with("https://") {
                    self.queue_open_external(&url);
                    return true;
                }
            }
            // 打开会话 / 消息链接 / 邀请链接失败（消息已删除、无权限、链接失效）：
            // 日志 + 可见错误（V3）；TDLib 给了文案就用它，别把真实原因盖成通用提示。
            eprintln!("[links] {extra} 失败：{message}");
            let text = if message.trim().is_empty() {
                crate::i18n::tr("LinkNotFound", "链接不存在")
            } else {
                message
            };
            crate::ui::components::toast::error(text);
            return true;
        }
        if kind.starts_with("internalLinkType") {
            // 链接类型已解析：原始 URL 的兜底记录可以释放了。
            self.link_requests.remove(extra);
            self.handle_internal_link(&kind, update);
            return true;
        }
        match kind.as_str() {
            "messageLinkInfo" => {
                self.link_requests.remove(extra);
                let Some((chat_id, message_id)) = message_link_target(update) else {
                    // 链接没解析出会话（已删除 / 私有且无权查看）：必须有可见错误（V3）。
                    eprintln!("[links] messageLinkInfo 没有可用的 chat_id：{update}");
                    crate::ui::components::toast::error(crate::i18n::tr(
                        "LinkNotFound",
                        "链接不存在",
                    ));
                    return true;
                };
                // 统一走 App 层跳转：打开会话（必要时先 getChat）→ 按目标拉历史 →
                // 居中高亮。资料页共享内容 / 搜索结果 / 消息链接共用这一条路径。
                // message_id = 0 表示链接只指向会话 / 话题，按普通打开处理。
                self.jump_to_message_in_chat(chat_id, message_id);
            }
            "chatInviteLinkInfo" => {
                let request = self.link_requests.remove(extra);
                let chat_id = crate::store::models::int_field(update, "chat_id").unwrap_or(0);
                if chat_id != 0 {
                    self.finish_link_chat(chat_id, false, None);
                } else if let Some(LinkRequest::Invite { url }) = request {
                    // 还没加入：先展示邀请资料，用户确认后才真正发加入请求。
                    let pending = PendingInviteJoin::from_info(url, update);
                    eprintln!(
                        "[links] 邀请链接待确认 members={} channel={} approval={}",
                        pending.member_count, pending.is_channel, pending.requires_approval
                    );
                    self.pending_invite_join = Some(pending);
                }
            }
            "chatJoinResultSuccess" => {
                let chat_id = crate::store::models::int_field(update, "chat_id").unwrap_or(0);
                if chat_id != 0 {
                    eprintln!("[links] 邀请链接加入成功 chat={chat_id}");
                    crate::ui::components::toast::success(crate::i18n::tr_owned(
                        "own.appdata.joined_the_chat",
                    ));
                    self.finish_link_chat(chat_id, false, None);
                }
            }
            "chatJoinResultRequestSent" => {
                eprintln!("[links] 邀请链接加入申请已提交");
                crate::ui::components::toast::info(crate::i18n::tr_owned(
                    "own.appdata.request_to_join_sent",
                ));
            }
            "chatJoinResultDeclined" => {
                eprintln!("[links] 邀请链接加入申请被拒绝");
                crate::ui::components::toast::error(crate::i18n::tr_owned(
                    "own.appdata.join_request_declined",
                ));
            }
            "chatJoinResultGuardBotApprovalRequired" => {
                eprintln!("[links] 邀请链接加入需要机器人审批");
                crate::ui::components::toast::warning(crate::i18n::tr_owned(
                    "own.common.approval_required",
                ));
            }
            "chat" => {
                let chat = update.get("chat").unwrap_or(update);
                let Some(chat_id) = crate::store::models::int_field(chat, "id") else {
                    return true;
                };
                let Some(request) = self.link_requests.remove(extra) else {
                    return true;
                };
                match request {
                    LinkRequest::OpenChat { profile, draft } => {
                        // 先切到目标会话（会回填该会话的云端草稿），再覆盖成链接携带的
                        // draft_text；这样不会把链接预填误存到上一个会话。
                        self.finish_link_chat(
                            chat_id,
                            profile,
                            (!draft.is_empty()).then_some(draft),
                        );
                    }
                    LinkRequest::BotStart {
                        start_parameter,
                        autostart,
                    } => {
                        let bot_user_id = chat
                            .pointer("/type/user_id")
                            .and_then(crate::store::models::int_of)
                            .unwrap_or(0);
                        if bot_user_id > 0 {
                            eprintln!(
                                "[links] bot start chat={chat_id} bot={bot_user_id} autostart={autostart}"
                            );
                            if autostart {
                                self.pending_bot_start = None;
                                let seq = self.next_link_seq();
                                self.queue.push(
                                    format!("link:botstart:{seq}"),
                                    Priority::High,
                                    td::send_bot_start_message(
                                        bot_user_id,
                                        chat_id,
                                        start_parameter,
                                    ),
                                );
                            } else {
                                // TDLib 说还没有会话记录（或被屏蔽）：先不发送，
                                // 打开会话后由底部 START 按钮触发发送。
                                self.pending_bot_start = Some(PendingBotStart {
                                    chat_id,
                                    bot_user_id,
                                    start_parameter,
                                });
                            }
                        }
                        self.finish_link_chat(chat_id, false, None);
                    }
                    _ => {}
                }
            }
            "user" => {
                let user = update.get("user").unwrap_or(update);
                let Some(user_id) = crate::store::models::int_field(user, "id") else {
                    return true;
                };
                if let Some(LinkRequest::OpenChat { profile, draft }) =
                    self.link_requests.remove(extra)
                {
                    let seq = self.next_link_seq();
                    let create_extra = format!("link:private:{seq}");
                    self.link_requests.insert(
                        create_extra.clone(),
                        LinkRequest::OpenChat { profile, draft },
                    );
                    self.queue.push(
                        create_extra,
                        Priority::High,
                        td::create_private_chat(user_id, false),
                    );
                }
            }
            // sendBotStartMessage 的成功回包：会话已经打开，不需要额外动作。
            "message" | "ok" => {}
            _ => {}
        }
        true
    }

    /// internalLinkType* → 具体请求 / 页面跳转。
    fn handle_internal_link(&mut self, kind: &str, update: &Value) {
        let text = |key: &str| -> String {
            update
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let flag =
            |key: &str| -> bool { update.get(key).and_then(Value::as_bool).unwrap_or(false) };
        match kind {
            "internalLinkTypePublicChat" => {
                self.link_search_chat(
                    &text("chat_username"),
                    text("draft_text"),
                    flag("open_profile"),
                );
            }
            "internalLinkTypeMessage" => self.link_request_message(&text("url")),
            // t.me/iv?url=…：TDLib 明确要求打开即时预览：复用 Mini App 的 WebView 窗口加载，
            // 地址不合规 / 后端不可用时由 `open_web_page_in_miniapp` 回退浏览器。
            "internalLinkTypeInstantView" => {
                let url = text("url");
                let fallback = text("fallback_url");
                let fallback = if fallback.trim().is_empty() {
                    url.clone()
                } else {
                    fallback
                };
                if url.trim().is_empty() {
                    if fallback.starts_with("http://") || fallback.starts_with("https://") {
                        self.queue_open_external(&fallback);
                    } else {
                        crate::ui::components::toast::error(crate::i18n::tr(
                            "LinkNotFound",
                            "链接不存在",
                        ));
                    }
                } else {
                    let avatar_chat_id = self.context_chat_id_for_avatar();
                    self.open_web_page_in_miniapp(&url, "", &fallback, avatar_chat_id);
                }
            }
            "internalLinkTypeChatInvite" => self.link_check_invite(&text("invite_link")),
            "internalLinkTypeUserPhoneNumber" => {
                let seq = self.next_link_seq();
                let extra = format!("link:phone:{seq}");
                self.link_requests.insert(
                    extra.clone(),
                    LinkRequest::OpenChat {
                        profile: flag("open_profile"),
                        draft: text("draft_text"),
                    },
                );
                self.queue.push(
                    extra,
                    Priority::High,
                    td::search_user_by_phone_number(text("phone_number"), false),
                );
            }
            "internalLinkTypeUserToken" => {
                let seq = self.next_link_seq();
                let extra = format!("link:token:{seq}");
                self.link_requests.insert(
                    extra.clone(),
                    LinkRequest::OpenChat {
                        profile: false,
                        draft: String::new(),
                    },
                );
                self.queue.push(
                    extra,
                    Priority::High,
                    td::search_user_by_token(text("token")),
                );
            }
            "internalLinkTypeBotStart" => {
                let seq = self.next_link_seq();
                let extra = format!("link:bot:{seq}");
                self.link_requests.insert(
                    extra.clone(),
                    LinkRequest::BotStart {
                        start_parameter: text("start_parameter"),
                        autostart: flag("autostart"),
                    },
                );
                self.queue.push(
                    extra,
                    Priority::High,
                    td::search_public_chat(text("bot_username")),
                );
            }
            // t.me/<bot>?startapp=<参数>：机器人主 Mini App。必须在客户端 WebView 里打开，
            // 交给系统浏览器只会落到 Telegram 官网。
            "internalLinkTypeMainWebApp" => {
                self.miniapp_open_link(&text("bot_username"), &text("start_parameter"), None);
            }
            // t.me/<bot>/<app>?startapp=<参数>：按短名指定的 Mini App（searchWebApp 后再取 URL）。
            "internalLinkTypeWebApp" => {
                self.miniapp_open_link(
                    &text("bot_username"),
                    &text("start_parameter"),
                    Some(&text("web_app_short_name")),
                );
            }
            "internalLinkTypeSavedMessages" => {
                if let Some(user_id) = self.self_user_id {
                    self.link_open_private_chat(user_id, false);
                } else {
                    crate::ui::components::toast::info(crate::i18n::tr_owned(
                        "own.appdata.your_own_profile_hasn_t_finished_loading_yet",
                    ));
                }
            }
            "internalLinkTypeMyProfilePage" => {
                // 资料页直接覆盖在右侧内容区（左侧保持当前栏目），和点头像打开资料页一致。
                let data = crate::store::profile::for_self(
                    &self.profile,
                    self.self_photo.clone(),
                    self.self_user_id,
                );
                self.open_profile(data);
            }
            "internalLinkTypeSettings" => {
                self.close_profile();
                self.route = Route::Settings;
                self.settings_page = SettingsPage::Home;
            }
            "internalLinkTypeContactsPage" => {
                self.close_profile();
                self.route = Route::Contacts;
            }
            "internalLinkTypeLanguagePack" => {
                self.request_page_transition(
                    crate::ui::layout::page_transition::Direction::Forward,
                    |app| {
                        app.close_profile();
                        app.route = Route::Settings;
                        app.settings_page = SettingsPage::Language;
                    },
                );
            }
            "internalLinkTypeProxy" => {
                self.request_page_transition(
                    crate::ui::layout::page_transition::Direction::Forward,
                    |app| {
                        app.close_profile();
                        app.route = Route::Settings;
                        app.settings_page = SettingsPage::Proxy;
                    },
                );
            }
            "internalLinkTypePremiumFeaturesPage" => {
                self.request_page_transition(
                    crate::ui::layout::page_transition::Direction::Forward,
                    |app| {
                        app.close_profile();
                        app.route = Route::Settings;
                        app.settings_page = SettingsPage::Stars;
                    },
                );
            }
            "internalLinkTypePremiumGiftPurchase" => {
                // The client has no in-app Premium gifting checkout. TDLib does
                // not provide an HTTPS form for this link type, so keep the
                // navigation inside the app instead of reporting a dead link.
                self.request_page_transition(
                    crate::ui::layout::page_transition::Direction::Forward,
                    |app| {
                        app.close_profile();
                        app.route = Route::Settings;
                        app.settings_page = SettingsPage::Stars;
                    },
                );
                crate::ui::components::toast::info(crate::i18n::tr_owned(
                    "own.appdata.this_link_type_isn_t_supported_yet",
                ));
            }
            "internalLinkTypeSearch" => {
                self.close_profile();
                self.route = Route::Chats;
            }
            "internalLinkTypeCallsPage" => {
                crate::ui::components::toast::info(crate::i18n::tr_owned(
                    "own.legacy.calls_aren_t_supported_yet_voice_and_video_calls_aren_t_implemen",
                ));
            }
            "internalLinkTypeUnknownDeepLink" => {
                let link = text("link");
                if link.starts_with("http://") || link.starts_with("https://") {
                    self.queue_open_external(&link);
                } else {
                    crate::ui::components::toast::warning(crate::i18n::tr_owned(
                        "own.appdata.couldn_t_open_this_link",
                    ));
                }
            }
            "internalLinkTypeOauth" | "internalLinkTypePassportDataRequest" => {
                // 从聊天里点到的 OAuth / Passport 链接不处理（也只在外部来源时处理）。
            }
            "internalLinkTypeQrCodeAuthentication" | "internalLinkTypeAuthenticationCode" => {
                crate::ui::components::toast::info(crate::i18n::tr_owned(
                    "own.appdata.scan_the_qr_code_or_enter_the_verification_code_on_the_login_scr",
                ));
            }
            other => {
                eprintln!("[links] 暂不支持 {other}");
                crate::ui::components::toast::info(crate::i18n::tr_owned(
                    "own.appdata.this_link_type_isn_t_supported_yet",
                ));
            }
        }
    }

    /// 聊天底部 START 按钮被按下：发送链接带来的 start 参数，并清掉待启动状态。
    pub(super) fn bot_start_clicked(&mut self, chat_id: i64) {
        let Some(pending) = self.pending_bot_start.take() else {
            return;
        };
        if pending.chat_id != chat_id {
            // 不是当前按钮对应的会话（按钮绘制与点击之间切了会话）：保留，不误发。
            self.pending_bot_start = Some(pending);
            return;
        }
        eprintln!("[links] bot start clicked chat={chat_id}");
        let seq = self.next_link_seq();
        self.queue.push(
            format!("link:botstart:{seq}"),
            Priority::High,
            td::send_bot_start_message(pending.bot_user_id, chat_id, pending.start_parameter),
        );
    }

    /// 绘制邀请确认弹窗，并把用户选择转成加入请求或取消。
    pub(crate) fn show_invite_join_prompt(&mut self, ctx: &egui::Context) {
        let action = if let Some(pending) = self.pending_invite_join.as_ref() {
            let data = crate::ui::overlays::invite_join::InviteJoinData {
                title: &pending.title,
                description: &pending.description,
                member_count: pending.member_count,
                is_channel: pending.is_channel,
                requires_approval: pending.requires_approval,
                photo: pending.photo.as_ref(),
                accent: pending.accent,
            };
            crate::ui::overlays::invite_join::show(ctx, &data)
        } else {
            return;
        };
        match action {
            Some(crate::ui::overlays::invite_join::InviteJoinAction::Confirm) => {
                let Some(pending) = self.pending_invite_join.take() else {
                    return;
                };
                eprintln!("[links] 邀请链接确认加入");
                let seq = self.next_link_seq();
                self.queue.push(
                    format!("link:join:{seq}"),
                    Priority::High,
                    td::join_chat_by_invite_link(pending.url),
                );
            }
            Some(crate::ui::overlays::invite_join::InviteJoinAction::Cancel) => {
                self.pending_invite_join = None;
                eprintln!("[links] 邀请链接已取消加入");
            }
            None => {}
        }
    }

    /// 打开会话；profile = true 时尽量先打开资料页。
    fn finish_link_chat(&mut self, chat_id: i64, profile: bool, draft: Option<String>) {
        if profile {
            if let Some(item) = self.chats.get(chat_id).cloned() {
                self.open_profile(crate::store::profile::for_chat(&item));
                return;
            }
        }
        self.request_page_transition(
            crate::ui::layout::page_transition::Direction::Forward,
            move |app| {
                app.close_profile();
                app.route = Route::Chats;
                app.open_chat(chat_id);
                if let Some(draft) = draft {
                    if app.selected_chat == Some(chat_id) {
                        app.draft = draft;
                        app.clear_draft_entities();
                    }
                }
            },
        );
    }
}

/// tg://user?id=123 / https://t.me/user?id=123 里的 user id。
fn parse_user_id_link(target: &str) -> Option<i64> {
    let query = target.split_once('?')?.1;
    for pair in query.split('&') {
        if let Some(value) = pair.strip_prefix("id=") {
            if let Ok(id) = value.parse::<i64>() {
                if id > 0 {
                    return Some(id);
                }
            }
        }
    }
    None
}

/// `getMessageLinkInfo` 回包 → （目标会话, 目标消息 id）。
///
/// - `message` 可以为 null：链接只指向会话 / 话题时返回 `(chat_id, 0)`；
/// - `chat_id` 为 0 表示链接没有解析出会话（失效 / 无权查看），返回 None，
///   调用方必须给可见错误，不能静默（V3）；
/// - 跨频道转发用**链接目标**的 chat_id + message id。转发来源（forward origin）的
///   源消息 id 只用于展示，跳到原频道不是这条链接的语义。
fn message_link_target(info: &Value) -> Option<(i64, i64)> {
    let chat_id = crate::store::models::int_field(info, "chat_id").filter(|id| *id != 0)?;
    let message_id = crate::store::models::int_at(info, "/message/id")
        .filter(|id| *id > 0)
        .unwrap_or(0);
    Some((chat_id, message_id))
}

fn raw_url_of(raw: &str) -> String {
    links::normalize(raw).unwrap_or_else(|| raw.trim().to_owned())
}
