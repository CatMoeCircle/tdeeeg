//! 账号与语言设置扩展状态（编辑资料、语言包）。
//!
//! 本文件由对应设置页子模块独占维护：页面需要的新选项状态都加在这里，
//! 不要改 `src/settings/mod.rs`（那边只挂一个字段）。

/// 编辑资料表单草稿的回填阶段。
///
/// TDLib 会持续推送 `updateUser` / `updateUserFullInfo`，无条件回填会把用户正在输入、
/// 还没保存的内容冲掉；但只在首帧回填又会让「资料比页面晚到」的情况永远显示空表单。
/// 所以按以下三段处理：
/// 页面首帧建的占位草稿 → 服务端资料回填 → 用户改过后不再覆盖。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DraftPhase {
    /// 页面首帧按当时的 profile 建的占位草稿（资料可能还没到）。
    #[default]
    Placeholder,
    /// 已经用服务端资料回填过。
    Hydrated,
    /// 用户改过：不再被服务端回包覆盖。
    Dirty,
}
/// 编辑资料表单草稿：页面先改草稿，点页头「保存」时写回 profile（没有取消）。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ProfileDraft {
    pub first_name: String,
    pub last_name: String,
    pub username: String,
    pub bio: String,
}

/// 个人主页频道的候选 / 当前频道（TDLib `getSuitablePersonalChats` 的 chat_ids → `getChat`）。
///
/// 只保存展示需要的字段。**不保存 @username**：候选行按用户要求不再显示 `@用户名`
/// （也是只显示），存一个没人读的字段会触发 dead_code。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PersonalChatCandidate {
    pub chat_id: i64,
    pub title: String,
    /// `chat.photo`（没有照片时界面按 accent 画渐变 + 首字母）。
    pub photo: Option<crate::store::models::AvatarPhoto>,
    /// 头像渐变下标（`avatar_accent_index`，与 ChatItem::accent 同一套色板）。
    pub accent: u8,
    /// 订阅者数量（TDLib `getSupergroupFullInfo.member_count`；None = 还没取到）。
    /// 频道名称下方显示，见 `settings_account::personal_chat_picker`。
    pub subscribers: Option<i32>,
}

impl PersonalChatCandidate {
    /// 合并频道信息：`getChat` / `updateChatTitle` / `updateChatPhoto` 各自只带部分字段，
    /// 空标题和缺照片不能把已经拿到的值清掉。
    pub fn merge(&mut self, other: &Self) {
        if other.chat_id != 0 {
            self.chat_id = other.chat_id;
        }
        if !other.title.trim().is_empty() {
            self.title = other.title.clone();
        }
        if other.photo.is_some() {
            self.photo = other.photo.clone();
        }
        self.accent = other.accent;
        // None 表示「这次没带订阅数」，不能用它把已取到的值清掉。
        self.subscribers = other.subscribers.or(self.subscribers);
    }
}

/// 账号与语言设置扩展状态（编辑资料、语言包）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AccountExtra {
    // ── 编辑资料 ────────────────────────────────────────────
    /// 表单草稿（None = 本帧要重新从 profile 生成；仅界面状态，不持久化）
    #[serde(skip)]
    pub draft: Option<ProfileDraft>,
    /// 本页草稿的「回填阶段」（仅界面状态，不持久化）。
    #[serde(skip)]
    pub draft_phase: DraftPhase,
    /// 头像弹窗（AvatarEditorDialog；仅界面状态，不持久化）
    #[serde(skip)]
    pub avatar_editor_open: bool,
    /// 头像底色（theme::AVATAR_GRADIENTS 下标：0 红 / 1 橙 / 2 紫 / 3 绿 / 4 青 / 5 蓝 / 6 粉）
    pub avatar_accent: usize,
    /// 用户是否手动改过「头像底色」。
    ///
    /// 没改过时跟随 TDLib 资料强调色（`user.profile_accent_color_id` / `accent_color_id`）；
    /// 改过之后以本地设置为准，不再被 `updateUser` 覆盖。
    pub avatar_accent_customized: bool,
    /// 手机号码信息弹窗（ChangePhoneDialog；仅界面状态，不持久化）
    #[serde(skip)]
    pub phone_open: bool,
    /// TDLib `getPhoneNumberInfo` 的本地化号码展示串（`+86 138 0013 8000`）。
    ///
    /// 空串 = 还没拿到格式化结果：界面回落 `profile.phone` 原值
    /// （先显示原值，权威格式回来后再替换）。
    #[serde(skip)]
    pub phone_display: String,
    /// 当前号码是匿名号（`phoneNumberInfo.is_anonymous`）。
    #[serde(skip)]
    pub phone_is_anonymous: bool,
    /// 用户名弹窗（UsernameDialog；仅界面状态，不持久化）
    #[serde(skip)]
    pub username_panel_open: bool,
    /// 附加用户名（活跃）
    pub extra_usernames: Vec<String>,
    /// 已停用用户名
    pub disabled_usernames: Vec<String>,
    /// 待添加用户名输入（仅界面状态，不持久化）
    #[serde(skip)]
    pub username_new: String,
    /// 生日行内面板（仅界面状态，不持久化）
    #[serde(skip)]
    pub birthday_panel_open: bool,
    /// YYYY-MM-DD，空串 = 未设置
    pub birthday: String,
    pub birthday_hide_year: bool,
    /// 个人频道弹窗（PersonalChatDialog；仅界面状态，不持久化）
    #[serde(skip)]
    pub channel_panel_open: bool,
    /// 当前个人主页频道 id（`userFullInfo.personal_chat_id`；0 = 未设置）。
    ///
    /// 选中判定只看这个 id，不比较 `@username` 字符串。
    pub personal_chat_id: i64,
    /// 当前个人主页频道的展示快照（标题 / 头像 / 头像底色；仅运行时）。
    #[serde(skip)]
    pub personal_channel: Option<PersonalChatCandidate>,
    /// TDLib getSuitablePersonalChats 返回的候选频道（仅运行时）。
    #[serde(skip)]
    pub personal_chat_candidates: Vec<PersonalChatCandidate>,
    /// 候选频道加载态（弹窗里显示「正在加载…」；仅运行时）。
    #[serde(skip)]
    pub personal_chats_loading: bool,

    // ── 业务信息（Telegram Business；TDLib userFullInfo 投影）────────
    #[serde(skip)]
    pub hours_panel_open: bool,
    pub hours_enabled: bool,
    pub hours_timezone: String,
    pub hours_days_enabled: Vec<bool>,
    pub hours_start: Vec<String>,
    pub hours_end: Vec<String>,
    #[serde(skip)]
    pub location_panel_open: bool,
    pub business_address: String,
    #[serde(skip)]
    pub chatbot_panel_open: bool,
    pub chatbot_username: String,

    // ── 语言 ────────────────────────────────────────────────
    #[serde(skip)]
    pub lang_query: String,
}

impl Default for AccountExtra {
    fn default() -> Self {
        Self {
            draft: None,
            draft_phase: DraftPhase::Placeholder,
            avatar_editor_open: false,
            avatar_accent: 0,
            avatar_accent_customized: false,
            phone_open: false,
            phone_display: String::new(),
            phone_is_anonymous: false,
            username_panel_open: false,
            extra_usernames: Vec::new(),
            disabled_usernames: Vec::new(),
            username_new: String::new(),
            birthday_panel_open: false,
            birthday: String::new(),
            birthday_hide_year: false,
            channel_panel_open: false,
            personal_chat_id: 0,
            personal_channel: None,
            personal_chat_candidates: Vec::new(),
            personal_chats_loading: false,

            hours_panel_open: false,
            hours_enabled: false,
            hours_timezone: String::new(),
            hours_days_enabled: vec![false; 7],
            hours_start: vec![String::new(); 7],
            hours_end: vec![String::new(); 7],
            location_panel_open: false,
            business_address: String::new(),
            chatbot_panel_open: false,
            chatbot_username: String::new(),

            lang_query: String::new(),
        }
    }
}

impl AccountExtra {
    /// 当前个人频道是否就是 `chat_id`（选中判定只看 id，不比较标题 / @username）。
    pub fn is_personal_chat_selected(&self, chat_id: i64) -> bool {
        self.personal_chat_id != 0 && self.personal_chat_id == chat_id
    }

    /// 切换当前个人频道（0 = 移除、回到未设置）。
    pub fn select_personal_chat(&mut self, chat_id: i64) {
        // 频道 / 超级群 id 本身就是负数（-100…），不能夹到 0：0 是「未设置」哨兵。
        self.personal_chat_id = chat_id;
        self.personal_channel = if self.personal_chat_id == 0 {
            None
        } else {
            self.personal_chat_candidates
                .iter()
                .find(|row| row.chat_id == self.personal_chat_id)
                .cloned()
        };
    }

    /// 服务端 `userFullInfo.personal_chat_id` → 状态。
    ///
    /// 只有 id 变化时才重置卡片快照，避免每来一条 userFullInfo 就把已经补好的
    /// 标题 / 头像覆盖成空。
    pub fn sync_personal_chat_id(&mut self, chat_id: i64) {
        if self.personal_chat_id == chat_id && (chat_id == 0 || self.personal_channel.is_some()) {
            return;
        }
        self.select_personal_chat(chat_id);
    }

    /// 用 `getSuitablePersonalChats` 的 `chat_ids` 重建候选表。
    ///
    /// 这是候选表的**唯一来源**：界面没有「输入 @ 用户名」的入口，也就没有别的路径能
    /// 往这里塞 id。已缓存过详情的 id 保留
    /// 标题 / 头像（重新打开弹窗不会闪一下空列表），新 id 先占位等 `getChat`。
    pub fn reset_personal_chat_candidates(&mut self, chat_ids: &[i64]) {
        let old = std::mem::take(&mut self.personal_chat_candidates);
        let mut rows: Vec<PersonalChatCandidate> = Vec::with_capacity(chat_ids.len());
        for id in chat_ids {
            // 只丢弃 TDLib 的「无会话」哨兵 0：频道 / 超级群 id 本身就是负数
            // （-100…），按 <= 0 过滤会把所有候选频道全删掉。
            if *id == 0 || rows.iter().any(|row| row.chat_id == *id) {
                continue;
            }
            rows.push(
                old.iter()
                    .find(|row| row.chat_id == *id)
                    .cloned()
                    .unwrap_or(PersonalChatCandidate {
                        chat_id: *id,
                        ..Default::default()
                    }),
            );
        }
        self.personal_chat_candidates = rows;
    }

    /// `getSupergroupFullInfo` 回包 → 只更新订阅者数量（不碰标题 / 头像 / 底色）。
    pub fn apply_personal_chat_subscribers(&mut self, chat_id: i64, count: i32) {
        let count = count.max(0);
        for row in &mut self.personal_chat_candidates {
            if row.chat_id == chat_id {
                row.subscribers = Some(count);
            }
        }
        if self.personal_chat_id != 0 && self.personal_chat_id == chat_id {
            self.personal_channel
                .get_or_insert_with(PersonalChatCandidate::default)
                .subscribers = Some(count);
        }
    }

    /// `getChat` / update 回包 → 候选表与当前频道卡片（同一份数据，两处一起刷新）。
    pub fn apply_personal_chat_info(&mut self, candidate: &PersonalChatCandidate) {
        for row in &mut self.personal_chat_candidates {
            if row.chat_id == candidate.chat_id {
                row.merge(candidate);
            }
        }
        if self.personal_chat_id != 0 && self.personal_chat_id == candidate.chat_id {
            self.personal_channel
                .get_or_insert_with(PersonalChatCandidate::default)
                .merge(candidate);
        }
    }

    /// 用户改过表单 → 草稿从此不再被服务端回包覆盖。
    pub fn mark_draft_dirty(&mut self) {
        self.draft_phase = DraftPhase::Dirty;
    }

    /// 服务端资料 → 回填编辑资料表单草稿（首次拿到数据 / 保存成功 /
    /// 资料刷新后都会调用）。
    ///
    /// 用户名在 `user` 回包里、简介在 `userFullInfo` 回包里，两份数据先后到达，各自到达时
    /// 都回填一次。用户已经改过草稿（`DraftPhase::Dirty`）时不覆盖，否则会把正在输入、
    /// 还没保存的内容冲掉。页面可能在资料回包之前就已渲染（进设置页的同一帧就发 getMe），
    ///
    /// 返回是否真的写进了草稿。
    pub fn hydrate_draft(&mut self, draft: ProfileDraft) -> bool {
        if self.draft_phase == DraftPhase::Dirty {
            return false;
        }
        self.draft = Some(draft);
        self.draft_phase = DraftPhase::Hydrated;
        true
    }

    /// 服务端 `usernames` 投影 → 弹窗里的用户名列表。
    ///
    /// TDLib 的 `active_usernames` 包含主用户名（`editable_username`），而弹窗把主用户名
    /// 固定画在最上面并禁止移动；其它活跃用户名必须排除主用户名，否则它会同时出现在
    /// 下方的可排序列表里，活跃计数也会多算一个。已停用列表同理做防御性过滤。
    pub fn set_usernames(&mut self, primary: &str, active: &[String], disabled: &[String]) {
        let primary = primary.trim().trim_start_matches('@');
        let extra = |names: &[String]| -> Vec<String> {
            let mut out: Vec<String> = Vec::with_capacity(names.len());
            for name in names {
                let name = name.trim().trim_start_matches('@');
                if name.is_empty() || (!primary.is_empty() && name == primary) {
                    continue;
                }
                if !out.iter().any(|existing| existing == name) {
                    out.push(name.to_owned());
                }
            }
            out
        };
        self.extra_usernames = extra(active);
        self.disabled_usernames = extra(disabled);
    }
}
