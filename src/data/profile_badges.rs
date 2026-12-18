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
            Self::Developer => "开发者",
            Self::Contributor => "贡献者",
            Self::OfficialGroup => "TDEEEG 官方群组",
        }
    }

    /// 当前语言下的悬浮提示（走 `tr_own` 的自有文案层）。
    pub fn label_text(self) -> String {
        crate::i18n::tr_own(self.label())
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
    let id = user_id?;
    if DEVELOPER_USER_IDS.contains(&id) {
        Some(RoleBadgeKind::Developer)
    } else if CONTRIBUTOR_USER_IDS.contains(&id) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn developer_and_contributor_ids_map_to_badges() {
        assert_eq!(
            user_role_badge(Some(5_895_998_976)),
            Some(RoleBadgeKind::Developer)
        );
        assert_eq!(
            user_role_badge(Some(6_271_483_068)),
            Some(RoleBadgeKind::Developer)
        );
        assert_eq!(user_role_badge(Some(1004)), None);
        assert_eq!(user_role_badge(None), None);
    }

    #[test]
    fn official_group_ids_map_to_badge() {
        assert_eq!(
            chat_role_badge(Some(-1_002_326_130_458)),
            Some(RoleBadgeKind::OfficialGroup)
        );
        assert_eq!(chat_role_badge(Some(1003)), None);
        assert_eq!(chat_role_badge(None), None);
    }
}
