//! Emoji 偏好（最近使用 / 肤色），按账户持久化。
//!
//! Settings::emoji 是当前账户的运行时视图；AccountSettings::emoji
//! （src/settings/account_scope.rs）负责把这份状态写进 <账户目录>/account.json，
//! 切换账户时与 profile / 壁纸一起换掉。纯数据（目录、搜索、肤色变体）在
//! src/data/emoji.rs。

use crate::data::emoji::EmojiRef;

pub use crate::data::emoji::SKIN_TONE_MAX;

/// 最近使用上限（超出后丢最旧的）。
pub const RECENT_LIMIT: usize = 35;

/// emoji 偏好：最近使用 + 当前肤色档位。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct EmojiPreferences {
    /// 最近使用：最新在前、按 EmojiRef 去重、最多 RECENT_LIMIT 条。
    pub recent: Vec<EmojiRef>,
    /// 肤色档位：0 = 默认（不加修饰符），1..=5 = 1F3FB..1F3FF。
    pub skin_tone: u8,
}

impl Default for EmojiPreferences {
    fn default() -> Self {
        Self {
            recent: Vec::new(),
            skin_tone: 0,
        }
    }
}

impl EmojiPreferences {
    /// 记录一次使用：去重后插到最前面，并截断到 RECENT_LIMIT；非法引用直接忽略。
    pub fn record(&mut self, emoji: impl Into<EmojiRef>) {
        let emoji = emoji.into();
        if !emoji.is_valid() {
            return;
        }
        self.recent.retain(|entry| entry != &emoji);
        self.recent.insert(0, emoji);
        self.recent.truncate(RECENT_LIMIT);
    }

    /// 清洗从磁盘 / 导入文件读到的值：丢弃非法引用、去重、截断，肤色越界回落到默认。
    pub fn sanitize(&mut self) {
        if self.skin_tone > SKIN_TONE_MAX {
            self.skin_tone = 0;
        }
        let mut seen = std::collections::HashSet::with_capacity(self.recent.len());
        self.recent
            .retain(|entry| entry.is_valid() && seen.insert(entry.clone()));
        self.recent.truncate(RECENT_LIMIT);
    }

    /// 设置肤色档位；越界值按「默认肤色」处理（0）。
    pub fn set_skin_tone(&mut self, tone: u8) {
        self.skin_tone = if tone > SKIN_TONE_MAX { 0 } else { tone };
    }

    /// 实际生效的肤色档位（防止外部直接写字段写坏）。
    pub fn effective_skin_tone(&self) -> u8 {
        if self.skin_tone > SKIN_TONE_MAX {
            0
        } else {
            self.skin_tone
        }
    }

    /// 是否存在最近使用记录（面板决定是否显示「最近」分类）。
    pub fn has_recent(&self) -> bool {
        !self.recent.is_empty()
    }
}

// ══════════════════════════════════════════════════════════════
// 测试
// ══════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{AccountSettings, Settings};

    #[test]
    fn defaults_are_empty_and_neutral() {
        let prefs = EmojiPreferences::default();
        assert!(prefs.recent.is_empty());
        assert_eq!(prefs.skin_tone, 0);
        assert_eq!(prefs.effective_skin_tone(), 0);
        assert!(!prefs.has_recent());
        assert_eq!(SKIN_TONE_MAX, 5);
        assert_eq!(RECENT_LIMIT, 35);
    }

    #[test]
    fn record_dedupes_newest_first_and_caps() {
        let mut prefs = EmojiPreferences::default();
        prefs.record(EmojiRef::unicode("😀"));
        prefs.record(EmojiRef::custom(7));
        prefs.record(EmojiRef::unicode("🚀"));

        assert_eq!(
            prefs.recent,
            vec![
                EmojiRef::unicode("🚀"),
                EmojiRef::custom(7),
                EmojiRef::unicode("😀"),
            ]
        );

        // 再次使用旧条目：移到最前而不是重复。
        prefs.record(EmojiRef::unicode("😀"));
        assert_eq!(prefs.recent.len(), 3);
        assert_eq!(prefs.recent[0], EmojiRef::unicode("😀"));
        assert_eq!(
            prefs
                .recent
                .iter()
                .filter(|e| **e == EmojiRef::unicode("😀"))
                .count(),
            1
        );

        // 上限 35：第 36 个把最旧的挤掉。
        for id in 1..=RECENT_LIMIT as i64 {
            prefs.record(EmojiRef::custom(id));
        }
        assert_eq!(prefs.recent.len(), RECENT_LIMIT);
        assert_eq!(prefs.recent[0], EmojiRef::custom(RECENT_LIMIT as i64));
        assert!(
            !prefs.recent.contains(&EmojiRef::unicode("😀")),
            "最早的一条应被挤掉"
        );
    }

    #[test]
    fn record_ignores_invalid_refs() {
        let mut prefs = EmojiPreferences::default();
        prefs.record(EmojiRef::unicode(""));
        prefs.record(EmojiRef::unicode("\u{7}"));
        prefs.record(EmojiRef::custom(0));
        prefs.record(EmojiRef::custom(-3));
        assert!(prefs.recent.is_empty());

        prefs.record(EmojiRef::custom(3));
        assert_eq!(prefs.recent, vec![EmojiRef::custom(3)]);
    }

    #[test]
    fn sanitize_cleans_untrusted_values() {
        let mut prefs = EmojiPreferences {
            recent: vec![
                EmojiRef::unicode("😀"),
                EmojiRef::unicode(""),
                EmojiRef::unicode("😀"), // 重复
                EmojiRef::unicode("\u{1b}"),
                EmojiRef::custom(0),
                EmojiRef::custom(9),
            ],
            skin_tone: 99,
        };
        prefs.sanitize();
        assert_eq!(
            prefs.recent,
            vec![EmojiRef::unicode("😀"), EmojiRef::custom(9)]
        );
        assert_eq!(prefs.skin_tone, 0);

        // 超长列表截断到上限，且保留原有顺序。
        let mut long = EmojiPreferences::default();
        for id in 1..=80 {
            long.recent.push(EmojiRef::custom(id));
        }
        long.sanitize();
        assert_eq!(long.recent.len(), RECENT_LIMIT);
        assert_eq!(long.recent[0], EmojiRef::custom(1));
    }

    #[test]
    fn skin_tone_is_clamped() {
        let mut prefs = EmojiPreferences::default();
        prefs.set_skin_tone(3);
        assert_eq!(prefs.effective_skin_tone(), 3);
        prefs.set_skin_tone(9);
        assert_eq!(prefs.skin_tone, 0);
        prefs.skin_tone = 200; // 外部直接写坏
        assert_eq!(prefs.effective_skin_tone(), 0);
    }

    #[test]
    fn preferences_roundtrip_through_json() {
        let mut prefs = EmojiPreferences::default();
        prefs.record(EmojiRef::unicode("😀"));
        prefs.record(EmojiRef::custom(42));
        prefs.set_skin_tone(2);

        let raw = serde_json::to_string(&prefs).unwrap();
        let back: EmojiPreferences = serde_json::from_str(&raw).unwrap();
        assert_eq!(back, prefs);

        // 旧配置没有 emoji 字段时回落默认值。
        let old: EmojiPreferences = serde_json::from_str("{}").unwrap();
        assert_eq!(old, EmojiPreferences::default());
        // 未知字段被忽略，不影响旧配置导入。
        let extra: EmojiPreferences =
            serde_json::from_str(r#"{"recent":[],"skin_tone":1,"unknown":true}"#).unwrap();
        assert_eq!(extra.skin_tone, 1);
    }

    #[test]
    fn settings_json_keeps_emoji_preferences() {
        let mut settings = Settings::default();
        settings.emoji.record(EmojiRef::unicode("🔥"));
        settings.emoji.set_skin_tone(4);

        let raw = serde_json::to_string(&settings).unwrap();
        let back: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(back.emoji, settings.emoji);

        // 旧文件（没有 emoji 字段）仍能读。
        let empty: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(empty.emoji, EmojiPreferences::default());
    }

    #[test]
    fn emoji_preferences_are_account_scoped() {
        let mut settings = Settings::default();
        settings.emoji.record(EmojiRef::unicode("😀"));
        settings.emoji.set_skin_tone(3);

        // from_settings：账户文件带走最近使用与肤色。
        let scoped = AccountSettings::from_settings(&settings);
        assert_eq!(scoped.emoji, settings.emoji);

        // apply_to：切换账户时覆盖当前设置。
        let mut other = Settings::default();
        other.emoji.record(EmojiRef::unicode("🚀"));
        scoped.apply_to(&mut other);
        assert_eq!(other.emoji, settings.emoji);

        // reset：全局 settings.json 不保留账户级 emoji 偏好。
        AccountSettings::reset(&mut other);
        assert_eq!(other.emoji, EmojiPreferences::default());
    }
}
