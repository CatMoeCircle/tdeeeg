//! 通知与隐私设置扩展状态。
//!
//! 本文件由 settings_security 页面独占维护：后新增的通知/隐私选项
//! （弹窗开关、行内表单、mock 例外列表）全部放在这里；
//! 不要改 src/settings/mod.rs（那边只挂一个 security_extra 字段）。

use crate::settings::Visibility;

/// 隐私项数量（与 settings_security 页里的 privacy_def 顺序一一对应）。
pub const PRIVACY_ITEM_COUNT: usize = 12;

/// 单个隐私项的「例外」列表（始终允许 / 始终禁止）。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PrivacyExceptions {
    pub always: Vec<String>,
    pub never: Vec<String>,
    /// 与服务端规则一一对应的用户 id（仅运行时，不持久化）。
    #[serde(skip)]
    pub always_ids: Vec<i64>,
    #[serde(skip)]
    pub never_ids: Vec<i64>,
    /// 行内输入草稿（仅界面状态，不持久化）
    #[serde(skip)]
    pub always_input: String,
    #[serde(skip)]
    pub never_input: String,
}

/// 通知与隐私设置扩展状态。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SecurityExtra {
    // ── 通知和声音──
    /// 通知里显示发送者姓名
    pub show_sender_name: bool,
    /// 窗口已在前台时仍弹通知
    pub when_app_focused: bool,
    /// 预览卡模式：0 = 私聊，1 = 群组
    pub preview_mode: usize,

    // ── 隐私：可见性项（旧字段仍在 settings.privacy 里）──
    pub bio: Visibility,
    pub birthdate: Visibility,
    pub audio: Visibility,
    pub calls: Visibility,
    pub gifts: Visibility,
    pub voice: Visibility,
    /// 私聊消息（三档是 所有人 / 联系人和 Premium / 付费）
    pub new_chat: Visibility,
    /// 通过手机号找到我
    pub phone_find: Visibility,
    /// 隐藏已读时间（最后上线时间项的附加开关）
    pub hide_read_time: bool,
    /// 当前打开弹窗的隐私项（None = 没有弹窗；仅界面状态，不持久化）
    #[serde(skip)]
    pub expanded_privacy: Option<usize>,
    /// 弹窗草稿已为哪一项落位（None = 未落位）。
    ///
    /// egui 立即模式下弹窗 body 每帧重跑，草稿必须放进 Settings 才能跨帧保存；
    #[serde(skip)]
    pub privacy_draft: Option<usize>,
    /// 草稿：可见性档位（所有人 / 我的联系人 / 没人）
    #[serde(skip)]
    pub privacy_draft_visibility: Visibility,
    /// 草稿：手机号「谁可以通过号码找到我」
    #[serde(skip)]
    pub privacy_draft_phone_find: Visibility,
    /// 草稿：隐藏已读时间
    #[serde(skip)]
    pub privacy_draft_hide_read: bool,
    /// 每个隐私项的例外列表
    pub privacy_exceptions: Vec<PrivacyExceptions>,

    // ── 两步验证弹窗（密码等敏感项不写盘）──
    #[serde(skip)]
    pub two_step_open: bool,
    #[serde(skip)]
    pub two_step_current: String,
    /// 认证门禁通过后记住的当前密码（只给 setPassword / setRecoveryEmailAddress 当 old 用；
    /// 仅界面状态，不持久化，关弹窗即清空）。
    #[serde(skip)]
    pub two_step_verified: String,
    #[serde(skip)]
    pub two_step_password: String,
    #[serde(skip)]
    pub two_step_confirm: String,
    #[serde(skip)]
    pub two_step_hint: String,
    #[serde(skip)]
    pub two_step_email: String,
    /// 两步验证弹窗当前步骤（仅界面状态，不持久化；见 settings_security::dialogs::TWO_STEP_*）
    #[serde(skip)]
    pub two_step_step: u8,
    /// 两步验证弹窗的校验错误（仅界面状态，不持久化）
    #[serde(skip)]
    pub two_step_error: String,
    /// 两步验证弹窗是否明文显示密码（仅界面状态，不持久化）
    #[serde(skip)]
    pub two_step_show: bool,
    /// 恢复邮箱验证码（仅界面状态，不持久化）
    #[serde(skip)]
    pub two_step_code: String,

    // ── 自动删除消息弹窗 ──
    #[serde(skip)]
    pub auto_delete_open: bool,
    pub auto_delete_custom: bool,
    /// 自定义自动删除：天 / 小时 / 分钟。
    pub custom_days: u32,
    pub custom_hours: u32,
    pub custom_minutes: u32,

    // ── 已屏蔽用户弹窗 ──
    #[serde(skip)]
    pub blocked_open: bool,
    #[serde(skip)]
    pub blocked_input: String,

    // ── 18+ 内容 ──
    pub ignore_sensitive: bool,
    /// 当前账号是否允许关闭敏感内容过滤（mock；false 时开关置灰说明）
    pub sensitive_available: bool,

    // ── 安全模式（lockdown）──
    pub lockdown_enabled: bool,
    pub lockdown_non_contacts: bool,
    pub lockdown_mini_apps: bool,
    pub lockdown_warn_files: bool,

    // ── 账号删除时间弹窗 ──
    #[serde(skip)]
    pub account_ttl_open: bool,
    pub account_ttl_days: u32,
    /// 两步验证的恢复邮箱（mock 展示）
    pub login_email_pattern: String,
}

impl Default for SecurityExtra {
    fn default() -> Self {
        let privacy_exceptions = vec![PrivacyExceptions::default(); PRIVACY_ITEM_COUNT];
        Self {
            show_sender_name: true,
            when_app_focused: true,
            preview_mode: 0,
            bio: Visibility::Everyone,
            birthdate: Visibility::Contacts,
            audio: Visibility::Everyone,
            calls: Visibility::Everyone,
            gifts: Visibility::Everyone,
            voice: Visibility::Everyone,
            new_chat: Visibility::Everyone,
            phone_find: Visibility::Everyone,
            hide_read_time: false,
            expanded_privacy: None,
            privacy_draft: None,
            privacy_draft_visibility: Visibility::Everyone,
            privacy_draft_phone_find: Visibility::Everyone,
            privacy_draft_hide_read: false,
            privacy_exceptions,
            two_step_open: false,
            two_step_current: String::new(),
            two_step_verified: String::new(),
            two_step_password: String::new(),
            two_step_confirm: String::new(),
            two_step_hint: String::new(),
            two_step_email: String::new(),
            two_step_step: 0,
            two_step_error: String::new(),
            two_step_show: false,
            two_step_code: String::new(),
            auto_delete_open: false,
            auto_delete_custom: false,
            custom_days: 0,
            custom_hours: 0,
            custom_minutes: 0,
            blocked_open: false,
            blocked_input: String::new(),
            ignore_sensitive: false,
            sensitive_available: true,
            lockdown_enabled: false,
            lockdown_non_contacts: true,
            lockdown_mini_apps: true,
            lockdown_warn_files: true,
            account_ttl_open: false,
            account_ttl_days: 365,
            login_email_pattern: String::new(),
        }
    }
}
