//! 设置页公共层：页面动作 / 服务端命令 / 返回值 / 预览账号 + 共用小组件（区块标题、卡片、分隔线、提示、链接行、开关行、选项卡）。

use crate::data::language::LanguageAction;
use crate::data::settings_page::SettingsPage;
use crate::store::models::AvatarPhoto;
use crate::theme;
use crate::ui::components::icons::{self, Icon};
use crate::ui::components::widgets;
use eframe::egui::{
    self, Color32, CornerRadius, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2,
};

/// 设置菜单点击结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsAction {
    None,
    Open(SettingsPage),
    /// 打开自己的资料页（设置主页资料卡 → 个人资料页）
    OpenProfile,
    NotImplemented(&'static str),
}

// ── 磁贴配色（Tailwind 色的近似值）───────────────────

pub(crate) fn section_header(ui: &mut Ui, label: &str) {
    ui.add_space(4.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::hover());
    let text = crate::i18n::tr_owned(label).to_uppercase();
    // text-sm（14）font-semibold uppercase tracking-wider text-gray-500
    let g = ui
        .painter()
        .layout_no_wrap(text, theme::bold_font(14.0), theme::text_muted());
    let w = g.size().x;
    ui.painter().galley(
        Pos2::new(rect.left(), rect.center().y - g.size().y * 0.5),
        g,
        theme::text_muted(),
    );
    let line = Rect::from_min_max(
        Pos2::new(rect.left() + w + 12.0, rect.center().y),
        Pos2::new(rect.right(), rect.center().y + 1.0),
    );
    ui.painter().rect_filled(line, 0.0, theme::divider());
    ui.add_space(4.0);
}

pub(crate) fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let dark = theme::is_dark();
    let fill = if dark {
        Color32::from_rgba_premultiplied(0x2c, 0x2c, 0x2c, 0xd9)
    } else {
        Color32::from_rgba_premultiplied(0xff, 0xff, 0xff, 0xb3)
    };
    let mut frame = egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(12))
        .inner_margin(egui::Margin::same(0));
    // 深色模式不描边：深色卡片底和页面底只差一档亮度，1px 浅色描边在深色底上
    // 看起来就是一条白线。深色层次只交给投影；浅色保留发丝线。
    if !dark {
        frame = frame.stroke(Stroke::new(
            1.0,
            Color32::from_rgba_premultiplied(0xe7, 0xe7, 0xe7, 0xcc),
        ));
    }
    frame
        .show(ui, |ui| {
            // 卡片宽度铺满可用宽度（Frame 默认按内容收缩）
            let width = ui.available_width();
            ui.set_width(width);
            add(ui)
        })
        .inner
}

pub(crate) fn divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme::divider());
}

/// 区块底部留白：pb-8（32）。
///
/// 不画整宽分隔线：区块分隔由下一个 `section_header` 的「标题 + 发丝线」承担。
pub(crate) fn section_end(ui: &mut Ui) {
    ui.add_space(32.0);
}

/// 区块下方说明文字。
pub(crate) fn hint(ui: &mut Ui, text: &str) {
    let width = ui.available_width();
    // 说明文字自动换行：窄屏 / 长句不再被裁掉。
    let galley = widgets::wrap_galley(ui, text, 12.0, theme::text_faint(), width);
    let height = (galley.size().y + 2.0).max(20.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    widgets::paint_wrapped(
        ui,
        Pos2::new(rect.left(), rect.top() + 2.0),
        &galley,
        theme::text_faint(),
    );
}

/// 预览卡：rounded-xl 边框 + 顶部标题栏（预览 / 副标题）+ 内容区。
pub(crate) fn preview_card(
    ui: &mut Ui,
    subtitle: &str,
    body_bg: Color32,
    add: impl FnOnce(&mut Ui),
) {
    egui::Frame::new()
        .fill(body_bg)
        .stroke(Stroke::new(1.0, theme::divider()))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(egui::Margin::same(0))
        .show(ui, |ui| {
            let width = ui.available_width();
            ui.set_width(width);
            // 标题栏：px-4 py-2（高 32），bg-gray-100 / dark:bg-gray-800
            let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::hover());
            ui.painter().rect_filled(
                rect,
                CornerRadius {
                    nw: 12,
                    ne: 12,
                    sw: 0,
                    se: 0,
                },
                theme::hover_bg(),
            );
            ui.painter().rect_filled(
                Rect::from_min_size(
                    Pos2::new(rect.left(), rect.bottom() - 1.0),
                    Vec2::new(width, 1.0),
                ),
                0.0,
                theme::divider(),
            );
            widgets::text(
                ui,
                Pos2::new(rect.left() + 16.0, rect.top() + 9.0),
                "ProfileBotPreviewTab",
                12.0,
                theme::text_muted(),
            );
            let g = ui.painter().layout_no_wrap(
                crate::i18n::tr_owned(subtitle),
                egui::FontId::proportional(12.0),
                theme::text_faint(),
            );
            ui.painter().galley(
                Pos2::new(rect.right() - 16.0 - g.size().x, rect.top() + 9.0),
                g,
                theme::text_faint(),
            );
            egui::Frame::new()
                .inner_margin(egui::Margin::same(16))
                .show(ui, |ui| {
                    let w = ui.available_width();
                    ui.set_width(w);
                    add(ui);
                });
        });
}

fn circle_icon(ui: &Ui, rect: Rect, icon: Icon, color: Color32) {
    // w-10 h-10 rounded-full bg-blue-100 / dark:bg-blue-500/20 + 品牌色图标
    let bg = if theme::is_dark() {
        theme::blend(theme::card_bg(), color, 0.2)
    } else {
        theme::blend(Color32::WHITE, color, 0.13)
    };
    ui.painter()
        .circle_filled(rect.center(), rect.width() * 0.5, bg);
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(rect.width() * 0.5)),
        color,
    );
}

/// 二级页入口行：40px 圆形软底图标 + 标题/说明 + 右侧当前值 + chevron，返回是否点击。
pub(crate) fn link_row(
    ui: &mut Ui,
    icon: Icon,
    color: Color32,
    title: &str,
    desc: &str,
    right: &str,
) -> bool {
    let width = ui.available_width();
    // 左侧 40pt 圆图标（16 边距 + 40）+ 12 间距；右侧给 chevron 留 40，非空 right 值再占自己的宽度。
    let right_g = if right.is_empty() {
        None
    } else {
        Some(ui.painter().layout_no_wrap(
            right.to_owned(),
            egui::FontId::proportional(12.0),
            theme::text_faint(),
        ))
    };
    let right_w = right_g.as_ref().map_or(0.0, |galley| galley.size().x + 8.0);
    let text_max = (width - 68.0 - 40.0 - right_w).max(60.0);
    // 标题 / 说明都自动换行，行高随内容增长（长说明不再单行溢出卡片）。
    // 没有说明时收成 60pt：图标仍然居中，不再为不存在的第二行留空。
    let title_g = widgets::wrap_galley(ui, title, 14.0, theme::text_primary(), text_max);
    let has_desc = !desc.trim().is_empty();
    let desc_g =
        has_desc.then(|| widgets::wrap_galley(ui, desc, 12.0, theme::text_faint(), text_max));
    let text_h = title_g.size().y + desc_g.as_ref().map_or(0.0, |galley| 2.0 + galley.size().y);
    let height = if has_desc {
        (text_h + 28.0).max(72.0)
    } else {
        60.0
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 0.0, theme::list_hover());
    }
    let circle = Rect::from_center_size(
        Pos2::new(rect.left() + 16.0 + 20.0, rect.center().y),
        Vec2::splat(40.0),
    );
    circle_icon(ui, circle, icon, color);
    let x = circle.right() + 12.0;
    let top = rect.center().y - text_h * 0.5;
    widgets::paint_wrapped(ui, Pos2::new(x, top), &title_g, theme::text_primary());
    if let Some(desc_g) = &desc_g {
        widgets::paint_wrapped(
            ui,
            Pos2::new(x, top + title_g.size().y + 2.0),
            desc_g,
            theme::text_faint(),
        );
    }
    if let Some(g) = right_g {
        ui.painter().galley(
            Pos2::new(
                rect.right() - 40.0 - g.size().x,
                rect.center().y - g.size().y * 0.5,
            ),
            g,
            theme::text_faint(),
        );
    }
    icons::paint(
        ui,
        Icon::ChevronRight,
        Rect::from_center_size(
            Pos2::new(rect.right() - 20.0, rect.center().y),
            Vec2::splat(16.0),
        ),
        theme::text_faint(),
    );
    resp.clicked()
}

pub(crate) fn switch_row(ui: &mut Ui, label: &str, desc: Option<&str>, value: &mut bool) -> bool {
    widgets::toggle_row_fixed(ui, None, label, desc, value)
}

pub(crate) fn segment_control(
    ui: &mut Ui,
    id_salt: &str,
    selected: &mut usize,
    labels: &[&str],
) -> bool {
    widgets::segmented(ui, id_salt, selected, labels)
}

/// 设置页提交给 App 的服务端动作。
///
/// 页面只负责收集草稿与产生命令；真正的 TDLib 请求、成功/失败反馈与刷新统一由 App 处理。
/// 纯客户端偏好（主题、字体、窗口行为等）不经过这里。
/// 壁纸页要 App 代发的 TDLib 动作。
///
/// 设置页拿不到 App：UI 只把意图放进 PageOutcome.commands，
/// 请求构造、回包处理与 toast 都在 src/app/wallpaper.rs（分层见 §5.1）。
///
/// 条目集合：列表来自 getInstalledBackgrounds，
/// 点击 = setDefaultBackground，右键菜单 = getBackgroundUrl（复制 t.me/bg 链接）
/// 与 removeInstalledBackground。右键菜单只有 share + delete 两项，
/// 没有单独的「预览」条目，所以这里也不造点了会跳别处的假条目（V2）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WallpaperCommand {
    /// 拉一次 getInstalledBackgrounds（for_dark = 深色主题那一套）。
    Refresh { for_dark: bool },
    /// 把某个已安装背景设为默认壁纸（setDefaultBackground）。
    ApplyDefault { background_id: i64 },
    /// 恢复默认壁纸（deleteDefaultBackground；同时清 store 里的默认背景缓存）。
    ResetDefault { for_dark: bool },
    /// 复制该背景的 t.me/bg 链接（getBackgroundUrl → 剪贴板）。
    Share { background_id: i64 },
    /// 从已安装背景里删掉（removeInstalledBackground）。
    Delete { background_id: i64 },
    /// 本地文件选择（浅色 / 深色各自独立，不覆盖另一套）。
    PickLocal { for_dark: bool },
}

pub enum SettingsCommand {
    SaveProfile {
        first: String,
        last: String,
        username: String,
        bio: String,
    },
    SetUsername(String),
    ToggleUsername {
        username: String,
        active: bool,
    },
    ReorderUsernames(Vec<String>),
    /// 设置个人主页频道（TDLib `setPersonalChat`；0 = 移除个人频道）。
    ///
    /// 只按 chat id：候选只能来自 `getSuitablePersonalChats`，没有「@用户名 → 搜索 → 设置」
    /// 这条路径（那等于能挂别人的频道）。
    SetPersonalChannelId(i64),
    SetBirthdate(String),
    SetProfilePhoto(std::path::PathBuf),
    DeleteProfilePhoto(i64),
    SetPrivacyVisibility {
        index: usize,
        visibility: crate::settings::Visibility,
    },
    AddPrivacyException {
        index: usize,
        always: bool,
        query: String,
    },
    RemovePrivacyException {
        index: usize,
        always: bool,
        user_id: i64,
    },
    SetTwoStepPassword {
        old: String,
        new: String,
        hint: String,
        email: String,
        remove: bool,
    },
    /// 认证门禁：校验两步验证的当前密码（TDLib `getRecoveryEmailAddress`，密码错直接报错）
    VerifyTwoStepPassword {
        password: String,
    },
    /// 只改恢复邮箱：TDLib `setRecoveryEmailAddress`（两步验证的邮箱步）
    SetRecoveryEmailAddress {
        password: String,
        email: String,
    },
    /// 校验恢复邮箱验证码：TDLib `checkRecoveryEmailAddressCode`
    CheckRecoveryEmailAddressCode(String),
    SetIgnoreSensitive(bool),
    SetAccountTtl(u32),
    SetDefaultAutoDelete(i32),
    SetPhoneFinding(crate::settings::Visibility),
    SetHideReadDate(bool),
    SetBusinessHours {
        enabled: bool,
        time_zone_id: String,
        intervals: Vec<(i32, i32)>,
    },
    SetBusinessLocation {
        address: String,
    },
    SetBusinessChatbot {
        username: String,
    },
    SetAutoDownload {
        enabled: bool,
        photo_mb: u32,
        video_mb: u32,
        file_mb: u32,
    },
    SearchAndBlock(String),
    /// AI：测试某个供应商的连接（provider 名称）
    AiTestProvider(String),
    /// AI：按最近对话总结某个接管私聊的风格画像（AiTakeoverChat.title）
    AiSummarizeStyle(String),
    /// AI：压缩某个接管私聊的上下文摘要（title）
    AiCompressTakeover(String),
    /// AI：保存搜索 API Key
    AiSaveSearchKey(String),
    /// AI：把设置里的 MCP 服务器值同步到 secrets.json（保存 / 删除后触发）
    AiMcpSyncSecrets,
    /// AI：测试某个 MCP 服务器连接（服务器名）
    AiTestMcp(String),
    /// AI：打开技能 Markdown 目录
    AiOpenSkillsDir,
    /// AI：立即重新扫描技能目录
    AiRefreshSkills,
    /// AI：用平台文件选择器选择技能 Markdown 文件
    AiPickSkillFiles,
    /// AI 会话管理：切换当前会话
    AiConversationSetActive {
        chat_id: i64,
        id: String,
    },
    /// AI 会话管理：打开会话所在聊天
    AiConversationOpen {
        chat_id: i64,
    },
    /// AI 会话管理：重命名 / 删除
    AiConversationRename {
        chat_id: i64,
        id: String,
        title: String,
    },
    AiConversationDelete {
        chat_id: i64,
        id: String,
    },

    UnblockSender(crate::settings::BlockedUser),
    TerminateSession(i64),
    TerminateOtherSessions,
    SetInactiveSessionTtl(i32),
    SetScopeNotification {
        index: usize,
        mute_for: Option<i32>,
        show_preview: bool,
    },
    SaveFolder {
        index: Option<usize>,
        name: String,
        included_chat_ids: Vec<i64>,
        excluded_chat_ids: Vec<i64>,
    },
    DeleteFolder(i32),
    SetFolderTags(bool),
    RefreshFolderInviteLinks(i32),
    CreateFolderInviteLink {
        folder_id: i32,
        name: String,
        chat_ids: Vec<i64>,
    },
    DeleteFolderInviteLink {
        folder_id: i32,
        invite_link: String,
    },
    PurchaseStars {
        currency: String,
        amount: i64,
        stars: i64,
    },
    ClearStorage {
        file_types: Vec<String>,
        chat_id: Option<i64>,
    },
    RefreshProxies,
    PingProxy(crate::settings::net::ProxyRow),
    AddProxy {
        server: String,
        port: i32,
        kind: usize,
        username: String,
        password: String,
        secret: String,
        path: String,
        comment: String,
        enable: bool,
    },
    EnableProxy(i32),
    UseSystemProxy,
    DisableProxy,
    RemoveProxy(i32),
    RefreshPage(SettingsPage),
    /// 对话壁纸页：已安装背景清单 / 应用 / 复制链接 / 删除（见 [WallpaperCommand]）。
    Wallpaper(WallpaperCommand),
    LoadMoreWallet,
    LoadMoreStars,
    RequestWalletSecret(String),
    /// 用户名模式：先解析收款人（searchPublicChat → getUserTonWalletAddresses），
    /// 拿到 user id 与钱包地址后由 App 回填到弹窗，用户再点一次才真正转账。
    ///
    /// 只带用户名：金额 / 备注留在设置里，由 App 在解析成功那一刻取快照
    /// （避免解析期间用户改了金额导致「确认的金额」和「发出去的金额」不一致）。
    ResolveWalletRecipient(String),
    /// 发起 TON 转账。金额单位是 nanogram（10^-9 Gram）整数：
    /// 页面用 `settings::server::parse_gram_nanograms` 从输入串直接算出来，
    /// 全程不经过 f64（十进制金额在浮点里会丢位，钱不能靠四舍五入）。
    SendWalletTransfer {
        /// 收款人 user id（0 = 只知道地址，TDLib 允许）。
        user_id: i64,
        /// TON 地址（完整串，不缩写）。
        address: String,
        /// 金额，nanogram。
        nanograms: i64,
        comment: String,
    },
    RequestStarWithdrawal {
        stars: i64,
        password: String,
    },
    /// 高级页「检查更新」：立即向更新通道查一次。
    CheckForUpdates,
    SendRaw(serde_json::Value),
    LogOut,
}

#[derive(Default)]
pub struct PageOutcome {
    pub back: bool,
    pub changed: bool,
    pub open: Option<SettingsPage>,
    /// 请求切到登录页（高级 → 账户 → 添加账户），由 App 切换顶层视图。
    pub open_login: bool,
    /// 高级 → 账户：点行切换活动账户，由 App 走既有 `switch_account` 路径。
    pub switch_account: Option<String>,
    /// 高级 → 账户：删除未登录账户的注册表条目与本地数据目录。
    pub delete_local_account: Option<String>,
    /// 页面内动作的一次性反馈（例如「缓存已清理」），由 App 显示到状态栏。
    pub note: Option<String>,
    /// 语言页需要 App 代发的 TDLib 动作。
    pub language: Option<LanguageAction>,
    /// 需要由 App 发送到 TDLib 的设置动作；一帧内可产生多条。
    pub commands: Vec<SettingsCommand>,
}

/// 外观页预览用到的当前账户信息（TitleBarEmojiStatus 只在 Premium 时显示）。
pub struct PreviewAccount<'a> {
    /// 显示名（昵称）
    pub name: &'a str,
    /// 头像照片；没有时退回渐变 + 首字母
    pub photo: Option<&'a AvatarPhoto>,
    /// 无照片时的渐变底色下标
    pub accent: u8,
    /// 是否 Premium（决定预览标题栏里是否画 emoji 状态槽）
    pub premium: bool,
    /// 自定义 emoji 状态 id（有则画 22px emoji，否则画星标）
    pub emoji_status: Option<i64>,
}

/// 「预览选项卡」：圆角 12，选中品牌色描边 + 品牌浅底。返回点击响应。
pub(crate) fn option_card(ui: &mut Ui, rect: Rect, id: egui::Id, selected: bool) -> Response {
    let resp = ui.interact(rect, id, Sense::click());
    let fill = if selected {
        theme::brand_softer()
    } else if theme::is_dark() {
        Color32::from_rgba_premultiplied(0x2c, 0x2c, 0x2c, 0xb3)
    } else {
        Color32::from_rgba_premultiplied(0xff, 0xff, 0xff, 0xb3)
    };
    ui.painter().rect_filled(rect, 12.0, fill);
    let border = if selected {
        theme::brand()
    } else {
        theme::divider()
    };
    // 卡片选中只换边框颜色（border 1px），不加粗
    ui.painter()
        .rect_stroke(rect, 12.0, Stroke::new(1.0, border), StrokeKind::Inside);
    resp
}
