//! Emoji 偏好（最近使用 / 肤色），跟随应用持久化（全局 settings.json）。
//!
//! 外观偏好不随账号切换：Settings::emoji 直接写进 <数据目录>/settings.json，
//! 与主题 / 壁纸 / 气泡设置一致。纯数据（目录、搜索、肤色变体）在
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
}
