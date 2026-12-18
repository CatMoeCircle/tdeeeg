//! TDLib 授权态模型与登录流程状态（开屏 / 手机号 / 验证码 / 两步验证）。
//!
//! - Booting.vue → 本模块的 AuthView::Splash（我们做成开屏动画，见 ui::layout::splash）
//! - LoginView.vue → AuthView::Login（ui::pages::login）
//! - login/Code.vue → AuthView::Code（ui::pages::login_code）
//! - login/Password.vue → AuthView::Password（ui::pages::login_password）
//! - WaitRegistration / WaitEmailAddress / WaitEmailCode → 注册 / 邮箱补全页
//! （ui::pages::login_register / ui::pages::login_email；未覆盖， 对应页面）
//!
//! 授权态没稳定之前不显示业务页面；所有跳转由
//! updateAuthorizationState 驱动，而不是固定 sleep 后猜。
//!
//! 这里只放「状态 + 表单数据 + 请求动作」，不画 UI，也不直接碰 TDLib：
//! 页面把用户操作变成 AuthAction 返回给 App，App 统一加 @extra 发出去。

use std::time::{Duration, Instant};

use serde_json::Value;

/// 登录流程所在页面（App 的顶层视图）。Main 才是业务主界面。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AuthView {
    /// 授权态未知 / TDLib 初始化中：开屏动画
    Splash,
    /// 手机号 + 二维码登录页
    Login,
    /// 短信/Telegram 验证码页
    Code,
    /// 两步验证密码页
    Password,
    /// 两步验证密码恢复（忘记密码 → 邮箱恢复码，仍属 WaitPassword）
    PasswordRecovery,
    /// 新账号注册页（authorizationStateWaitRegistration）
    Register,
    /// 登录邮箱补全页（authorizationStateWaitEmailAddress）
    EmailAddress,
    /// 邮箱验证码页（authorizationStateWaitEmailCode）
    EmailCode,
    /// 已登录，业务主界面
    Main,
}

/// 开屏最短展示时间：授权态很快稳定时也先播完这一段，避免闪一下登录页。
pub const SPLASH_MIN: Duration = Duration::from_millis(700);
/// 开屏退场时长（图标先淡出，之后圆形遮罩向外展开）
pub const SPLASH_FADE: Duration = Duration::from_millis(480);
/// 「下一步」请求锁超时：TDLib 没响应时按钮不能永久卡死。
pub const PENDING_TIMEOUT: Duration = Duration::from_secs(20);

/// 验证码来源（TDLib authenticationCodeType*）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CodeKind {
    #[default]
    Unknown,
    TelegramMessage,
    Sms,
    Fragment,
    Call,
    FlashCall,
    MissedCall,
}

impl CodeKind {
    /// 验证码页说明文案。
    pub fn description(self) -> &'static str {
        match self {
            Self::TelegramMessage => "验证码已发送到你的 Telegram 应用。",
            Self::Sms => "验证码已通过短信发送。",
            Self::Fragment => "验证码已发送到 Fragment 短信服务。",
            Self::Call => "你将接到电话，听取验证码。",
            Self::FlashCall => "你将接到一通闪信电话，号码中包含验证码。",
            Self::MissedCall | Self::Unknown => "我们已将验证码发送到您的其他设备。",
        }
    }
}

/// authorizationStateWaitCode 里的验证码说明。
#[derive(Clone, Debug, Default)]
pub struct CodeInfo {
    pub phone_number: String,
    pub kind: CodeKind,
    /// 验证码位数（TDLib type.length；缺失时按 5）
    pub length: usize,
    /// 重新发送倒计时（TDLib 返回，当前页面暂未展示）
    pub timeout: Option<i64>,
}

impl CodeInfo {
    fn from_value(value: Option<&Value>) -> Self {
        let Some(value) = value else {
            return Self::default();
        };
        let ty = value.get("type");
        let kind = match ty
            .and_then(|t| t.get("@type"))
            .and_then(Value::as_str)
            .unwrap_or("")
        {
            "authenticationCodeTypeTelegramMessage" => CodeKind::TelegramMessage,
            "authenticationCodeTypeSms" => CodeKind::Sms,
            "authenticationCodeTypeFragment" => CodeKind::Fragment,
            "authenticationCodeTypeCall" => CodeKind::Call,
            "authenticationCodeTypeFlashCall" => CodeKind::FlashCall,
            "authenticationCodeTypeMissedCall" => CodeKind::MissedCall,
            _ => CodeKind::Unknown,
        };
        let length = ty
            .and_then(|t| t.get("length"))
            .and_then(Value::as_u64)
            .map(|v| v as usize)
            .filter(|v| *v > 0)
            .unwrap_or(5);
        Self {
            phone_number: value
                .get("phone_number")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            kind,
            length,
            timeout: value.get("timeout").and_then(Value::as_i64),
        }
    }
}

/// authorizationStateWaitEmailCode 里的邮箱验证码说明。
#[derive(Clone, Debug, Default)]
pub struct EmailCodeInfo {
    /// 收件邮箱的打码形式（TDLib email_address_pattern，例如 a***@gmail.com）
    pub email_pattern: String,
    /// 验证码位数（0 = 未知）
    pub length: usize,
}

impl EmailCodeInfo {
    fn from_value(value: Option<&Value>) -> Self {
        let Some(value) = value else {
            return Self::default();
        };
        Self {
            email_pattern: value
                .get("email_address_pattern")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            length: value
                .get("length")
                .and_then(Value::as_u64)
                .map(|v| v as usize)
                .unwrap_or(0),
        }
    }
}

/// authorizationStateWaitPassword 里的提示。
#[derive(Clone, Debug, Default)]
pub struct PasswordInfo {
    pub hint: String,
    /// 是否绑定了恢复邮箱
    pub has_recovery_email: bool,
    /// 恢复邮箱的打码形式（TDLib recovery_email_address_pattern）
    pub recovery_email_pattern: String,
}

impl PasswordInfo {
    fn from_value(value: &Value) -> Self {
        Self {
            hint: value
                .get("password_hint")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            has_recovery_email: value
                .get("has_recovery_email_address")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            recovery_email_pattern: value
                .get("recovery_email_address_pattern")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
        }
    }
}

/// TDLib 授权态（authorizationState* 的子集；未识别的一律 Unknown）。
#[derive(Clone, Debug, Default)]
pub enum AuthState {
    #[default]
    Unknown,
    WaitTdlibParameters,
    WaitEncryptionKey,
    WaitPhoneNumber,
    WaitCode(CodeInfo),
    WaitPassword(PasswordInfo),
    WaitOtherDeviceConfirmation {
        link: String,
    },
    WaitRegistration,
    WaitEmailAddress,
    WaitEmailCode(EmailCodeInfo),
    WaitPremiumPurchase,
    Ready,
    Closing,
    LoggingOut,
    Closed,
}

impl AuthState {
    pub fn from_value(value: &Value) -> Self {
        let kind = value.get("@type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "authorizationStateWaitTdlibParameters" => Self::WaitTdlibParameters,
            "authorizationStateWaitEncryptionKey" => Self::WaitEncryptionKey,
            "authorizationStateWaitPhoneNumber" => Self::WaitPhoneNumber,
            "authorizationStateWaitCode" => {
                Self::WaitCode(CodeInfo::from_value(value.get("code_info")))
            }
            "authorizationStateWaitPassword" => Self::WaitPassword(PasswordInfo::from_value(value)),
            "authorizationStateWaitOtherDeviceConfirmation" => Self::WaitOtherDeviceConfirmation {
                link: value
                    .get("link")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
            },
            "authorizationStateWaitRegistration" => Self::WaitRegistration,
            "authorizationStateWaitEmailAddress" => Self::WaitEmailAddress,
            "authorizationStateWaitEmailCode" => {
                Self::WaitEmailCode(EmailCodeInfo::from_value(value.get("code_info")))
            }
            "authorizationStateWaitPremiumPurchase" => Self::WaitPremiumPurchase,
            "authorizationStateReady" => Self::Ready,
            "authorizationStateClosing" => Self::Closing,
            "authorizationStateLoggingOut" => Self::LoggingOut,
            "authorizationStateClosed" => Self::Closed,
            _ => Self::Unknown,
        }
    }

    /// 授权态 → 页面。初始化中间态落在开屏上，不闪登录页。
    ///
    /// App 的 apply_auth_state 负责带副作用的跳转；这里保留纯映射便于对照 路由表。
    #[cfg(test)]
    pub fn view(&self) -> AuthView {
        match self {
            Self::Ready => AuthView::Main,
            Self::WaitCode(_) => AuthView::Code,
            Self::WaitPassword(_) => AuthView::Password,
            Self::WaitRegistration => AuthView::Register,
            Self::WaitEmailAddress => AuthView::EmailAddress,
            Self::WaitEmailCode(_) => AuthView::EmailCode,
            Self::WaitPhoneNumber
            | Self::WaitOtherDeviceConfirmation { .. }
            | Self::WaitPremiumPurchase => AuthView::Login,
            // 未知 / 初始化 / 关闭中：继续开屏
            Self::Unknown
            | Self::WaitTdlibParameters
            | Self::WaitEncryptionKey
            | Self::Closing
            | Self::LoggingOut
            | Self::Closed => AuthView::Splash,
        }
    }

    /// 开屏/标题栏上的简短状态文案。
    pub fn label(&self) -> &'static str {
        match self {
            Self::Unknown => "检查登录状态",
            Self::WaitTdlibParameters => "加载 TDLib",
            Self::WaitEncryptionKey => "打开本地数据库",
            Self::WaitPhoneNumber => "等待手机号登录",
            Self::WaitCode(_) => "等待验证码",
            Self::WaitPassword(_) => "等待两步验证",
            Self::WaitOtherDeviceConfirmation { .. } => "等待扫码确认",
            Self::WaitRegistration => "等待注册",
            Self::WaitEmailAddress => "等待邮箱地址",
            Self::WaitEmailCode(_) => "等待邮箱验证码",
            Self::WaitPremiumPurchase => "等待 Premium 购买",
            Self::Ready => "已登录",
            Self::Closing => "正在关闭会话",
            Self::LoggingOut => "正在退出登录",
            Self::Closed => "会话已关闭",
        }
    }
}

/// 一个国家/地区（TDLib getCountries 的 countryInfo）。
#[derive(Clone, Debug, Default)]
pub struct Country {
    /// ISO 3166-1 alpha-2
    pub code: String,
    /// TDLib 官方本地名
    pub name: String,
    /// 英文名（登录页展示用）
    pub english_name: String,
    /// 官方国旗 emoji（TDLib flag_emoji）
    pub flag: String,
    pub calling_codes: Vec<String>,
}

impl Country {
    pub fn display_name(&self) -> &str {
        if !self.english_name.is_empty() {
            &self.english_name
        } else if !self.name.is_empty() {
            &self.name
        } else {
            &self.code
        }
    }

    pub fn primary_calling_code(&self) -> &str {
        self.calling_codes.first().map(String::as_str).unwrap_or("")
    }

    /// 命中搜索词：英文名 / 本地名 / 区号 / ISO 码。
    pub fn matches(&self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        let kw = query.to_lowercase();
        let kw_digits = kw.trim_start_matches('+');
        self.english_name.to_lowercase().contains(&kw)
            || self.name.to_lowercase().contains(&kw)
            || self.code.to_lowercase().contains(&kw)
            || self
                .calling_codes
                .iter()
                .any(|c| c.contains(kw_digits) || format!("+{c}").contains(&kw))
    }
}

/// 国家/地区下拉的兜底列表（TDLib getCountries 返回前 / 演示模式用）。
/// 顺序按 常用置顶：CN/HK/MO/TW/US/JP/SG。
pub fn fallback_countries() -> Vec<Country> {
    const ROWS: &[(&str, &str, &str, &str, &[&str])] = &[
        ("CN", "中国", "China", "🇨🇳", &["86"]),
        ("HK", "中国香港", "Hong Kong", "🇭🇰", &["852"]),
        ("MO", "中国澳门", "Macau", "🇲🇴", &["853"]),
        ("TW", "中国台湾", "Taiwan", "🇹🇼", &["886"]),
        ("US", "美国", "United States", "🇺🇸", &["1"]),
        ("JP", "日本", "Japan", "🇯🇵", &["81"]),
        ("SG", "新加坡", "Singapore", "🇸🇬", &["65"]),
        ("GB", "英国", "United Kingdom", "🇬🇧", &["44"]),
        ("RU", "俄罗斯", "Russia", "🇷🇺", &["7"]),
        ("KR", "韩国", "South Korea", "🇰🇷", &["82"]),
        ("DE", "德国", "Germany", "🇩🇪", &["49"]),
        ("FR", "法国", "France", "🇫🇷", &["33"]),
        ("IN", "印度", "India", "🇮🇳", &["91"]),
        ("BR", "巴西", "Brazil", "🇧🇷", &["55"]),
    ];
    ROWS.iter()
        .map(|(code, name, english, flag, codes)| Country {
            code: (*code).to_owned(),
            name: (*name).to_owned(),
            english_name: (*english).to_owned(),
            flag: (*flag).to_owned(),
            calling_codes: codes.iter().map(|c| (*c).to_owned()).collect(),
        })
        .collect()
}

/// 正在等待 TDLib 响应的请求（锁按钮 / 显示 spinner）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthPending {
    Phone,
    Code,
    Password,
    Qr,
    Register,
    Email,
    EmailCode,
    PasswordRecovery,
    PasswordRecover,
}

/// 用户操作 → 需要 App 发给 TDLib 的请求。
#[derive(Clone, Debug)]
pub enum AuthAction {
    /// setAuthenticationPhoneNumber
    SetPhone(String),
    /// checkAuthenticationCode
    CheckCode(String),
    /// checkAuthenticationPassword
    CheckPassword(String),
    /// requestAuthenticationPasswordRecovery（WaitPassword：忘记密码 → 发恢复码）
    RequestPasswordRecovery,
    /// recoverAuthenticationPassword（用恢复码停用两步验证密码）
    RecoverPassword(String),
    /// registerUser（WaitRegistration：新账号补名字）
    RegisterUser {
        first_name: String,
        last_name: String,
    },
    /// setAuthenticationEmailAddress（WaitEmailAddress）
    SetEmail(String),
    /// checkAuthenticationEmailCode（WaitEmailCode）
    CheckEmailCode(String),
    /// requestQrCodeAuthentication
    RequestQrCode,
    /// getCountries
    GetCountries,
    /// 打开登录设置弹窗（语言 / API / 代理）
    ToggleLoginSettings,
    /// 登录设置里切换界面语言（有缓存立即生效；未缓存由 App 在线补拉）
    ApplyLanguage {
        pack_id: String,
        native_name: String,
    },
    /// 开屏错误态里的「重试」：重建 TDLib 客户端
    RetryStartup,
    /// 应用 API 参数并重建 TDLib 客户端
    ApplyApi {
        test_dc: bool,
        api_id: String,
        api_hash: String,
    },
    /// 设置数据目录（None = 恢复默认便携目录）；重启后生效
    SetDataLocation { path: Option<String> },
    /// 应用登录设置代理（跟随系统 / 系统 / 禁用 / 自定义，含 Web 代理）
    ApplyProxy {
        mode: usize,
        kind: usize,
        host: String,
        port: u16,
        path: String,
        secret: String,
    },
    /// 「添加账户」登录页的「返回」：退回设置 → 高级
    CancelAddAccount,
    /// 登录页「已登录账户」列表：切回那个账户
    SwitchAccount(String),
    /// 重复登录确认框里点了「切换」：放弃这次登录，转到那个已登录账户
    /// （AuthorizationViewModel.SendExecute 的确认分支）
    SwitchToDuplicateAccount(String),
    /// 重复登录提示里点「取消」：留在当前登录页，号码不动
    DismissDuplicateLogin,
}

/// 重复登录确认框的数据：「号码 X 已经是本机的账户 Y」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateLoginPrompt {
    /// 已经登录的那个账户（确认「切换」时的目标）
    pub account_id: String,
    pub account_name: String,
    pub account_subtitle: String,
    /// 本次要登录的号码（E.164，正文里展示）
    pub phone: String,
}

/// 登录流程的全部可变状态（App 持有；页面只借用，不各自存一份）。
pub struct AuthSession {
    pub state: AuthState,
    pub countries: Vec<Country>,
    pub countries_requested: bool,

    // 手机号页
    /// 只存数字（含国际区号），发送时补 +
    pub phone: String,
    pub country_code: String,
    pub country_open: bool,
    pub country_query: String,
    /// 二维码链接（WaitOtherDeviceConfirmation.link）
    pub qr_link: String,
    pub qr_requested: bool,
    /// 最近一次二维码请求的时间：链接迟迟不来时按它退避重试。
    pub qr_requested_at: Option<Instant>,
    /// 已连续请求次数：网络/代理不通时避免无限重发，也给连接提示用。
    pub qr_attempts: u8,
    /// 失败后的下一次重试时间（成功/初次请求时为 None）。
    pub qr_retry_at: Option<Instant>,

    // 验证码页 / 两步验证页
    pub code: String,
    pub password: String,
    pub show_password: bool,
    /// 忘记密码时恢复码发送到的邮箱（打码形式；来自 WaitPassword 或请求响应）
    pub recovery_email_pattern: String,
    pub recovery_code: String,

    // 注册 / 邮箱补全页
    pub first_name: String,
    pub last_name: String,
    pub email: String,
    pub email_code: String,

    /// 当前请求锁（20s 后自动解锁）
    pub pending: Option<AuthPending>,
    pub pending_since: Option<Instant>,
    /// 密码错误的输入框抖动截止时间
    pub shake_until: Option<Instant>,
    /// 登录页临时警告（注册 / 邮箱 / Premium 等状态）
    pub notice: Option<String>,
    /// 待确认的重复登录：「这个号码已经在本机另一个账户登录了」。
    ///
    /// 发号码之前先比对已登录账户
    /// 命中就弹确认框而不是继续登录。确认之前**不发送** setAuthenticationPhoneNumber。
    pub duplicate_login: Option<DuplicateLoginPrompt>,
}

impl Default for AuthSession {
    fn default() -> Self {
        Self::new()
    }
}

impl AuthSession {
    pub fn new() -> Self {
        Self {
            state: AuthState::Unknown,
            countries: fallback_countries(),
            countries_requested: false,
            phone: String::new(),
            country_code: String::new(),
            country_open: false,
            country_query: String::new(),
            qr_link: String::new(),
            qr_requested: false,
            qr_requested_at: None,
            qr_attempts: 0,
            qr_retry_at: None,
            code: String::new(),
            password: String::new(),
            show_password: false,
            recovery_email_pattern: String::new(),
            recovery_code: String::new(),
            first_name: String::new(),
            last_name: String::new(),
            email: String::new(),
            email_code: String::new(),
            pending: None,
            pending_since: None,
            shake_until: None,
            notice: None,
            duplicate_login: None,
        }
    }

    /// 授权态推进：同步页面所需的数据（二维码链接 / 验证码说明 / 密码提示）。
    pub fn set_state(&mut self, value: &Value) {
        let state = AuthState::from_value(value);
        match &state {
            AuthState::WaitOtherDeviceConfirmation { link } => {
                self.qr_link = link.clone();
                self.qr_requested = false;
                self.qr_requested_at = None;
                self.qr_attempts = 0;
            }
            AuthState::WaitCode(_) => {
                // 一旦流程往前走，还没确认的重复登录提示就过期了（例如用户改用了扫码）。
                self.duplicate_login = None;
                self.code.clear();
                self.clear_pending();
                self.notice = None;
            }
            AuthState::WaitPassword(info) => {
                self.password.clear();
                self.show_password = false;
                self.recovery_email_pattern = info.recovery_email_pattern.clone();
                self.recovery_code.clear();
                self.clear_pending();
                self.notice = None;
            }
            AuthState::WaitPhoneNumber => {
                self.duplicate_login = None;
                self.qr_link.clear();
                self.qr_requested = false;
                self.qr_requested_at = None;
                self.qr_attempts = 0;
                self.clear_pending();
                self.notice = None;
            }
            AuthState::WaitRegistration => {
                self.first_name.clear();
                self.last_name.clear();
                self.clear_pending();
                self.notice = None;
            }
            AuthState::WaitEmailAddress => {
                self.email.clear();
                self.clear_pending();
                self.notice = None;
            }
            AuthState::WaitEmailCode(_) => {
                self.email_code.clear();
                self.clear_pending();
                self.notice = None;
            }
            AuthState::WaitPremiumPurchase => {
                self.notice =
                    Some("目前无法处理,您似乎需要须购买 Telegram Premium 才能登录".to_owned());
                self.clear_pending();
            }
            AuthState::Ready => {
                self.clear_pending();
                self.notice = None;
            }
            _ => {}
        }
        self.state = state;
    }

    /// 记下一次二维码请求：既驱动「正在获取二维码」占位，也用于超时重试。
    pub fn note_qr_request(&mut self) {
        self.qr_requested = true;
        self.qr_requested_at = Some(Instant::now());
        self.qr_attempts = self.qr_attempts.saturating_add(1);
        self.qr_retry_at = None;
    }

    /// 二维码请求失败：按 5s 退避安排下一次。
    ///
    /// `ANOTHER_AUTHORIZATION_QUERY` 表示上一笔请求还在推进（TDLib 的正常时序），
    /// 这时不能当成失败——继续等链接即可，否则会不停重发把自己顶死。
    pub fn note_qr_error(&mut self, message: &str) {
        if message.to_uppercase().contains("ANOTHER_AUTHORIZATION") {
            return;
        }
        self.qr_requested = false;
        self.qr_retry_at = Some(Instant::now() + Duration::from_secs(5));
    }

    /// 是否该（重新）请求二维码。
    ///
    /// 只在两种情况下重发：还没请求过；或者上一次请求明确失败（`note_qr_error`
    /// 设了 5s 退避）。请求发出后 TDLib 可能要等服务器很久才回链接，此时**不能**
    /// 重发——否则第二笔会立刻收到 `ANOTHER_AUTHORIZATION_QUERY`。
    pub fn qr_needs_retry(&self, now: Instant) -> bool {
        if !self.qr_link.is_empty() || self.qr_attempts >= 6 {
            return false;
        }
        if !self.qr_requested {
            return true;
        }
        self.qr_retry_at.map(|at| now >= at).unwrap_or(false)
    }

    /// 二维码链接还没到（占位要显示加载环而不是「点击显示」）。
    pub fn qr_waiting(&self) -> bool {
        self.qr_requested && self.qr_link.is_empty()
    }

    pub fn code_info(&self) -> Option<&CodeInfo> {
        match &self.state {
            AuthState::WaitCode(info) => Some(info),
            _ => None,
        }
    }

    pub fn password_info(&self) -> Option<&PasswordInfo> {
        match &self.state {
            AuthState::WaitPassword(info) => Some(info),
            _ => None,
        }
    }

    pub fn email_code_info(&self) -> Option<&EmailCodeInfo> {
        match &self.state {
            AuthState::WaitEmailCode(info) => Some(info),
            _ => None,
        }
    }

    /// 是否正在等 TDLib 响应（含 20s 超时兜底）。
    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn set_pending(&mut self, pending: AuthPending) {
        self.pending = Some(pending);
        self.pending_since = Some(Instant::now());
    }

    pub fn clear_pending(&mut self) {
        self.pending = None;
        self.pending_since = None;
    }

    /// 每帧推进：请求锁超时、抖动动画截止。
    pub fn tick(&mut self, now: Instant) {
        if let Some(since) = self.pending_since {
            if now.duration_since(since) > PENDING_TIMEOUT {
                self.clear_pending();
            }
        }
        if let Some(until) = self.shake_until {
            if now >= until {
                self.shake_until = None;
            }
        }
    }

    pub fn shake(&mut self) {
        self.shake_until = Some(Instant::now() + Duration::from_millis(420));
    }

    pub fn is_shaking(&self, now: Instant) -> bool {
        self.shake_until.map(|until| now < until).unwrap_or(false)
    }

    /// 当前国家（可能不在列表里）。
    pub fn country(&self) -> Option<&Country> {
        self.countries.iter().find(|c| c.code == self.country_code)
    }

    /// 按搜索词过滤并排序国家（常用置顶 → 英文名）。
    pub fn filtered_countries(&self) -> Vec<&Country> {
        const PRIORITY: [&str; 7] = ["CN", "HK", "MO", "TW", "US", "JP", "SG"];
        let mut list: Vec<&Country> = self
            .countries
            .iter()
            .filter(|c| c.matches(self.country_query.trim()))
            .collect();
        list.sort_by(|a, b| {
            let pa = PRIORITY.iter().position(|p| *p == a.code);
            let pb = PRIORITY.iter().position(|p| *p == b.code);
            match (pa, pb) {
                (Some(pa), Some(pb)) => pa.cmp(&pb),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => a
                    .display_name()
                    .to_lowercase()
                    .cmp(&b.display_name().to_lowercase()),
            }
        });
        list
    }

    /// 用户输入手机号：只保留数字，并按区号自动识别国家（输入框 → 选择器联动）。
    pub fn set_phone_input(&mut self, text: &str) {
        self.phone = crate::phone::digits_only(text);
        self.detect_country_from_phone();
    }

    /// 输入框展示文本：带 `+` 和按国家分组的空格/连字符。
    pub fn phone_display(&self) -> String {
        crate::phone::format_display(&self.phone)
    }

    /// 从已输入的数字识别国家：先按 libphonenumber 元数据匹配（+7 能区分 RU/KZ
    /// 等共享区号；+1 的 NANP 按主地区 US 兜底），失败再退回 TDLib 国家列表里的
    /// 最长区号前缀（号码太短时的兜底）。
    fn detect_country_from_phone(&mut self) {
        if self.phone.is_empty() {
            // 号码删空后不再保留上一次识别的国家，登录页回到未选国家状态并显示空白国旗占位。
            self.country_code.clear();
            return;
        }
        if let Some(code) = crate::phone::detect_country(&self.phone) {
            if self.countries.iter().any(|country| country.code == code) {
                if code != self.country_code {
                    self.country_code = code;
                }
                return;
            }
        }
        let mut best: Option<(usize, String)> = None;
        for country in &self.countries {
            for code in &country.calling_codes {
                if self.phone.starts_with(code)
                    && best
                        .as_ref()
                        .map(|(len, _)| code.len() > *len)
                        .unwrap_or(true)
                {
                    best = Some((code.len(), country.code.clone()));
                }
            }
        }
        if let Some((_, code)) = best {
            if code != self.country_code {
                self.country_code = code;
            }
        }
    }

    /// 用户手动选国家：把已输入号码的旧区号换成新国家的区号。
    pub fn select_country(&mut self, code: &str) {
        let national = {
            let old_codes = self
                .country()
                .map(|c| c.calling_codes.clone())
                .unwrap_or_default();
            old_codes
                .iter()
                .find(|prefix| self.phone.starts_with(prefix.as_str()))
                .map(|prefix| self.phone[prefix.len()..].to_owned())
                .unwrap_or_else(|| self.phone.clone())
        };
        self.country_code = code.to_owned();
        let prefix = self
            .country()
            .map(|c| c.primary_calling_code().to_owned())
            .unwrap_or_default();
        self.phone = format!("{prefix}{national}");
        self.country_query.clear();
        self.country_open = false;
    }

    /// 可发送的 E.164 号码（+ 开头）。
    pub fn phone_e164(&self) -> Option<String> {
        if self.phone.chars().filter(char::is_ascii_digit).count() < 5 {
            None
        } else {
            Some(format!("+{}", self.phone))
        }
    }

    /// getCountries 返回后的解析。
    pub fn set_countries(&mut self, value: &Value) {
        let Some(list) = value.get("countries").and_then(Value::as_array) else {
            return;
        };
        let countries: Vec<Country> = list
            .iter()
            .filter(|c| !c.get("is_hidden").and_then(Value::as_bool).unwrap_or(false))
            .map(|c| Country {
                code: c
                    .get("country_code")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                name: c
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                english_name: c
                    .get("english_name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                flag: c
                    .get("flag_emoji")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                calling_codes: c
                    .get("calling_codes")
                    .and_then(Value::as_array)
                    .map(|codes| {
                        codes
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default(),
            })
            .filter(|c| !c.code.is_empty())
            .collect();
        if !countries.is_empty() {
            self.countries = countries;
            // 默认不预选国家（登录页默认空，输入区号后再自动识别）；
            // 只有已有选择失效时才退回 CN / 第一个。
            if !self.country_code.is_empty() && self.country().is_none() {
                self.country_code = self
                    .countries
                    .iter()
                    .find(|c| c.code == "CN")
                    .or_else(|| self.countries.first())
                    .map(|c| c.code.clone())
                    .unwrap_or_default();
            }
            self.detect_country_from_phone();
        }
    }

    /// 请求失败：解锁按钮，返回给用户看的文案。
    pub fn on_request_error(&mut self, message: &str) -> String {
        self.clear_pending();
        map_auth_error(message)
    }

    /// 调试用：构造登录页/验证码页/密码页的预览状态（TD_VIEW=...）。
    pub fn mock_preview(view: &str) -> Self {
        let mut session = Self::new();
        session.countries = fallback_countries();
        // 预览用完整国际号码（手机号页展示 +86 138 0013 8000；code 页也用同一号码）
        session.phone = "8613800138000".to_owned();
        session.country_code = "CN".to_owned();
        match view {
            "code" => {
                session.state = AuthState::WaitCode(CodeInfo {
                    phone_number: "+8613800138000".to_owned(),
                    kind: CodeKind::Sms,
                    length: 5,
                    timeout: Some(60),
                });
                session.code = "12".to_owned();
            }
            "password" => {
                session.state = AuthState::WaitPassword(PasswordInfo {
                    hint: "生日或常用密码".to_owned(),
                    has_recovery_email: true,
                    recovery_email_pattern: "a***@lovelace.dev".to_owned(),
                });
                session.password = "hunter2".to_owned();
            }
            "recovery" => {
                let pattern = "a***@lovelace.dev".to_owned();
                session.state = AuthState::WaitPassword(PasswordInfo {
                    hint: "生日或常用密码".to_owned(),
                    has_recovery_email: true,
                    recovery_email_pattern: pattern.clone(),
                });
                session.recovery_email_pattern = pattern;
                session.recovery_code = "123456".to_owned();
            }
            "register" => {
                session.state = AuthState::WaitRegistration;
                session.first_name = "Ada".to_owned();
                session.last_name = "Lovelace".to_owned();
            }
            "email" => {
                session.state = AuthState::WaitEmailAddress;
                session.email = "ada@lovelace.dev".to_owned();
            }
            "email-code" => {
                session.state = AuthState::WaitEmailCode(EmailCodeInfo {
                    email_pattern: "a***@lovelace.dev".to_owned(),
                    length: 5,
                });
                // 与验证码页一样只预填两位，避免演示构建一进页就自动提交
                session.email_code = "12".to_owned();
            }
            "login" => {
                let link = "tg://login?token=AQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
                session.state = AuthState::WaitOtherDeviceConfirmation {
                    link: link.to_owned(),
                };
                session.qr_link = link.to_owned();
            }
            _ => {}
        }
        session
    }
}

/// 把 TDLib error.message 映射为用户可读文案。
pub fn map_auth_error(message: &str) -> String {
    let upper = message.to_uppercase();
    if upper.contains("PHONE_NUMBER_INVALID") {
        "手机号无效".to_owned()
    } else if upper.contains("PHONE_NUMBER_FLOOD") || upper.contains("PHONE_FLOOD") {
        "尝试过于频繁，请稍后再试".to_owned()
    } else if upper.contains("PHONE_NUMBER_BANNED") {
        "该手机号已被封禁".to_owned()
    } else if upper.contains("RECOVERY_CODE_INVALID") {
        "恢复码无效，请检查后重试".to_owned()
    } else if upper.contains("RECOVERY_CODE_EXPIRED") {
        "恢复码已过期，请重新获取".to_owned()
    } else if upper.contains("PHONE_CODE_EMPTY")
        || upper.contains("PHONE_CODE_INVALID")
        || upper.contains("CODE_INVALID")
    {
        "验证码无效，请检查后重试".to_owned()
    } else if upper.contains("PHONE_CODE_EXPIRED") {
        "验证码已过期，请重新获取".to_owned()
    } else if upper.contains("PASSWORD_HASH_INVALID") || upper.contains("PASSWORD_INVALID") {
        "密码错误".to_owned()
    } else if upper.contains("EMAIL_VERIFY_EXPIRED") {
        "邮箱验证码已过期".to_owned()
    } else if upper.contains("EMAIL_INVALID") || upper.contains("EMAIL_ADDRESS_INVALID") {
        "邮箱地址无效".to_owned()
    } else if upper.contains("EMAIL_NOT_ALLOWED") || upper.contains("EMAIL_ADDRESS_NOT_ALLOWED") {
        "此邮箱不允许用于登录".to_owned()
    } else if upper.contains("FIRSTNAME_INVALID") {
        "名字无效".to_owned()
    } else if upper.contains("LASTNAME_INVALID") {
        "姓氏无效".to_owned()
    } else if upper.contains("FLOOD_WAIT") || upper.contains("FLOOD") {
        "操作过于频繁，请稍后再试".to_owned()
    } else if upper.contains("TOO MANY REQUESTS") || upper.contains("RETRY AFTER") {
        // TDLib 的 429 直接给 "Too Many Requests: retry after N"，这里把秒数带出来，
        // 否则界面上是一句英文原文。
        match flood_retry_seconds(message) {
            Some(seconds) => format!("操作过于频繁，请 {seconds} 秒后再试"),
            None => "操作过于频繁，请稍后再试".to_owned(),
        }
    } else if message.is_empty() {
        "发送请求失败".to_owned()
    } else {
        message.to_owned()
    }
}

/// 从 TDLib 的 429 文案里取出等待秒数（"Too Many Requests: retry after 966"）。
fn flood_retry_seconds(message: &str) -> Option<u64> {
    let lower = message.to_lowercase();
    let at = lower.find("retry after")?;
    lower[at + "retry after".len()..]
        .trim_start()
        .split(|c: char| !c.is_ascii_digit())
        .find(|part| !part.is_empty())?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn maps_flood_wait_with_seconds() {
        assert_eq!(
            map_auth_error("Too Many Requests: retry after 966"),
            "操作过于频繁，请 966 秒后再试"
        );
        assert_eq!(
            map_auth_error("429: retry after 5"),
            "操作过于频繁，请 5 秒后再试"
        );
        assert_eq!(
            map_auth_error("TOO MANY REQUESTS"),
            "操作过于频繁，请稍后再试"
        );
        assert_eq!(map_auth_error("FLOOD_WAIT_30"), "操作过于频繁，请稍后再试");
    }

    #[test]
    fn clearing_phone_resets_detected_country() {
        let mut session = AuthSession::new();
        session.set_phone_input("+86 138 0013 8000");
        assert_eq!(session.country_code, "CN");

        session.set_phone_input("");
        assert!(session.phone.is_empty());
        assert!(session.country_code.is_empty());
        assert!(session.country().is_none());

        session.set_phone_input("+1 202 555 0123");
        assert_eq!(session.country_code, "US");
        session.set_phone_input("+");
        assert!(session.country_code.is_empty());
    }

    #[test]
    fn parses_email_code_state_and_routes_views() {
        let value = json!({
            "@type": "authorizationStateWaitEmailCode",
            "code_info": {
                "@type": "emailAddressAuthenticationCodeInfo",
                "email_address_pattern": "a***@example.com",
                "length": 6
            }
        });
        match AuthState::from_value(&value) {
            AuthState::WaitEmailCode(info) => {
                assert_eq!(info.email_pattern, "a***@example.com");
                assert_eq!(info.length, 6);
            }
            other => panic!("unexpected state: {other:?}"),
        }
        assert!(matches!(
            AuthState::WaitRegistration.view(),
            AuthView::Register
        ));
        assert!(matches!(
            AuthState::WaitEmailAddress.view(),
            AuthView::EmailAddress
        ));
        assert!(matches!(
            AuthState::WaitEmailCode(EmailCodeInfo::default()).view(),
            AuthView::EmailCode
        ));
    }

    #[test]
    fn maps_registration_and_email_errors() {
        assert_eq!(map_auth_error("EMAIL_INVALID"), "邮箱地址无效");
        assert_eq!(map_auth_error("EMAIL_NOT_ALLOWED"), "此邮箱不允许用于登录");
        assert_eq!(map_auth_error("EMAIL_VERIFY_EXPIRED"), "邮箱验证码已过期");
        assert_eq!(map_auth_error("FIRSTNAME_INVALID"), "名字无效");
        assert_eq!(map_auth_error("LASTNAME_INVALID"), "姓氏无效");
        assert_eq!(
            map_auth_error("RECOVERY_CODE_INVALID"),
            "恢复码无效，请检查后重试"
        );
        assert_eq!(
            map_auth_error("RECOVERY_CODE_EXPIRED"),
            "恢复码已过期，请重新获取"
        );
    }

    #[test]
    fn parses_password_recovery_fields() {
        let value = json!({
            "@type": "authorizationStateWaitPassword",
            "password_hint": "pet name",
            "has_recovery_email_address": true,
            "recovery_email_address_pattern": "a***@example.com"
        });
        match AuthState::from_value(&value) {
            AuthState::WaitPassword(info) => {
                assert!(info.has_recovery_email);
                assert_eq!(info.recovery_email_pattern, "a***@example.com");
            }
            other => panic!("unexpected state: {other:?}"),
        }
    }
}
