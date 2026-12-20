//! 资料页名称旁的角色标识。
//!
//! 这些**不是 TDLib 字段**：用硬编码 id 表给应用开发者、贡献者与官方群组挂
//! tdeeeg logo 小圆徽章，悬浮出提示。

/// 名称旁的角色标识种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoleBadgeKind {
    /// 应用开发者
    Developer,
    /// 贡献者（名单预留）
    Contributor,
    /// 官方群组
    OfficialGroup,
}

impl RoleBadgeKind {
    /// 悬浮提示文案。
    pub fn label(self) -> &'static str {
        match self {
            Self::Developer => "own.web.developer_3e1274e4",
            Self::Contributor => "own.web.contributor_336baab0",
            Self::OfficialGroup => "own.web.tdeeeg_official_group_084423be",
        }
    }

    /// 当前语言下的悬浮提示（走 `tr_owned` 的自有文案层）。
    pub fn label_text(self) -> String {
        crate::i18n::tr_owned(self.label())
    }
}

/// 开发者用户 ID（硬编码）。
pub const DEVELOPER_USER_IDS: &[i64] = &[5_895_998_976, 6_271_483_068];

/// 贡献者用户 ID（预留名单，登记后自动展示贡献者标识）。
pub const CONTRIBUTOR_USER_IDS: &[i64] = &[];

/// 官方群组 chat ID（-100… 形式）。
pub const OFFICIAL_GROUP_CHAT_IDS: &[i64] =
    &[-1_002_326_130_458, -1_002_147_217_798, -1_003_309_418_919];

/// 用户资料页的角色标识：开发者优先，其次贡献者。
pub fn user_role_badge(user_id: Option<i64>) -> Option<RoleBadgeKind> {
    classify_user(user_id?, DEVELOPER_USER_IDS, CONTRIBUTOR_USER_IDS)
}

/// 用户角色判定本体：名单作为参数传入，便于单测覆盖贡献者与「兼具开发者 / 贡献者」的优先级。
fn classify_user(user_id: i64, developers: &[i64], contributors: &[i64]) -> Option<RoleBadgeKind> {
    if developers.contains(&user_id) {
        Some(RoleBadgeKind::Developer)
    } else if contributors.contains(&user_id) {
        Some(RoleBadgeKind::Contributor)
    } else {
        None
    }
}

/// 频道 / 群组资料页的角色标识：官方群组。
pub fn chat_role_badge(chat_id: Option<i64>) -> Option<RoleBadgeKind> {
    let id = chat_id?;
    OFFICIAL_GROUP_CHAT_IDS
        .contains(&id)
        .then_some(RoleBadgeKind::OfficialGroup)
}
