//! Emoji 目录与搜索（框架无关的纯数据层）。
//!
//! 数据来源：`assets/data/emoji-catalog.json`（由脚本生成，8 个分类共 1872 项原始数据，
//! 8 个分类共 1872 项原始数据，运行时再按 apple.ttf cmap 过滤不可渲染序列）。本模块只做解析、
//! 分类、搜索与肤色变体，不依赖 UI 框架与设置层；最近使用的持久化在
//! `src/settings/emoji.rs`（`EmojiPreferences`）。
//!
//! 目录在首次访问时解析一次并全局只读（`OnceLock`）；解析阶段过滤空串、
//! 控制字符、重复 glyph 与当前 emoji 字体缺失的码位，因此 `catalog()` 不会产生黑框。

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// 生成器输出的原始条目总数；运行时会再按字体覆盖过滤。
pub const CATALOG_LEN: usize = 1872;

static EMOJI_FACE: OnceLock<Option<ttf_parser::Face<'static>>> = OnceLock::new();

fn emoji_face() -> Option<&'static ttf_parser::Face<'static>> {
    EMOJI_FACE
        .get_or_init(|| ttf_parser::Face::parse(crate::data::font_apple_emoji(), 0).ok())
        .as_ref()
}

fn has_emoji_bitmap(face: &ttf_parser::Face<'_>, ch: char) -> bool {
    let Some(glyph) = face.glyph_index(ch) else {
        return false;
    };
    let tables = face.tables();
    if let Some(image) = tables.cbdt.and_then(|cbdt| cbdt.get(glyph, u16::MAX)) {
        return matches!(image.format, ttf_parser::RasterImageFormat::PNG)
            && image.width > 0
            && image.height > 0
            && image
                .data
                .starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])
            && image.data.len() >= 24
            && &image.data[12..16] == b"IHDR";
    }
    tables
        .sbix
        .and_then(|sbix| sbix.best_strike(u16::MAX))
        .and_then(|strike| strike.get(glyph))
        .is_some_and(|image| !image.data.is_empty())
}

/// 当前内置 emoji 字体是否有每个可见码位的实际彩色位图。
///
/// ZWJ、变体选择符、键帽组合符与 flag tag 不占可见字形，不参与覆盖判断；
/// 肤色修饰符与区域指示符必须真实存在，避免组合后出现方框。
pub fn is_renderable(emoji: &str) -> bool {
    if !is_clean_emoji(emoji) {
        return false;
    }
    let Some(face) = emoji_face() else {
        // 内置字体损坏时交给系统回退，不要把整个目录清空。
        return true;
    };
    let visible: Vec<char> = emoji
        .chars()
        .filter(|ch| {
            let cp = *ch as u32;
            !matches!(cp, 0x200D | 0xFE0E | 0xFE0F | 0x20E3) && !(0xE0020..=0xE007F).contains(&cp)
        })
        .collect();
    // 国旗与键帽由系统字体/文本塑形合成，apple.ttf 不提供整套位图；
    // 它们只需 cmap 覆盖，不能按单字形 CBDT 过滤掉。
    if visible.iter().all(|ch| is_regional_indicator(*ch)) || emoji.contains('\u{20E3}') {
        return visible.iter().all(|ch| face.glyph_index(*ch).is_some());
    }
    visible.iter().all(|ch| has_emoji_bitmap(face, *ch))
}

/// 肤色档位下限：1 = 1F3FB（浅）。
pub const SKIN_TONE_MIN: u8 = 1;
/// 肤色档位上限：5 = 1F3FF（深）。
pub const SKIN_TONE_MAX: u8 = 5;

/// 可持久化的 emoji 引用。
///
/// 最近使用列表要同时容纳普通 Unicode emoji 与自定义 emoji（TDLib document id），
/// 所以用枚举表达；`key()` 给出与变体无关的稳定字符串键（去重 / 落盘都可用）。
/// 回应栏在没有「最近使用」时的兜底 emoji。
///
/// Telegram 客户端首次使用回应时不会给一排空白：它展示默认的常用表情。
/// 我们从 TDLib `getMessageAvailableReactions` 拿到真实可用列表后优先用它，
/// 拿不到（还没回包 / 无权限）时才用这一组，保证右键菜单顶部的回应栏始终有内容。
/// 注意：Telegram 的回应用「规范 emoji」，心形是 U+2764 单码位（不带 U+FE0F 变体选择符）。
/// 带变体选择符的 "❤️" 发给 TDLib `getEmojiReaction` 会返回 404，动画无法加载。
pub const DEFAULT_QUICK_REACTIONS: [&str; 6] = ["👍", "❤", "🔥", "🥰", "👏", "😁"];

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmojiRef {
    /// Unicode emoji（可能含变体选择符 / ZWJ 序列）
    Unicode(String),
    /// 自定义 emoji：TDLib 文档 id
    Custom(i64),
}

impl EmojiRef {
    pub fn unicode(emoji: impl Into<String>) -> Self {
        Self::Unicode(emoji.into())
    }

    pub fn custom(id: i64) -> Self {
        Self::Custom(id)
    }

    /// 稳定键：`u:<glyph>` / `c:<id>`。
    pub fn key(&self) -> String {
        match self {
            Self::Unicode(emoji) => format!("u:{emoji}"),
            Self::Custom(id) => format!("c:{id}"),
        }
    }

    /// 从 `key()` 的格式还原；格式不对或值非法时返回 `None`。
    pub fn from_key(key: &str) -> Option<Self> {
        let parsed = if let Some(rest) = key.strip_prefix("u:") {
            Self::Unicode(rest.to_owned())
        } else {
            let id = key.strip_prefix("c:")?.parse::<i64>().ok()?;
            Self::Custom(id)
        };
        parsed.is_valid().then_some(parsed)
    }

    /// 是否可以写进最近使用：Unicode 非空且不含控制字符；自定义 id 必须为正。
    pub fn is_valid(&self) -> bool {
        match self {
            Self::Unicode(emoji) => is_clean_emoji(emoji),
            Self::Custom(id) => *id > 0,
        }
    }

    pub fn as_unicode(&self) -> Option<&str> {
        match self {
            Self::Unicode(emoji) => Some(emoji.as_str()),
            Self::Custom(_) => None,
        }
    }

    pub fn as_custom(&self) -> Option<i64> {
        match self {
            Self::Custom(id) => Some(*id),
            Self::Unicode(_) => None,
        }
    }
}

impl From<&EmojiRef> for EmojiRef {
    fn from(value: &EmojiRef) -> Self {
        value.clone()
    }
}

// ══════════════════════════════════════════════════════════════
// EmojiCategory：分类（Recent 是虚拟分类，目录里没有它的条目）
// ══════════════════════════════════════════════════════════════

/// emoji 面板的分类（顺序即面板分类栏顺序）。
///
/// `Recent` 是「最近使用」虚拟分类：条目来自设置层的
/// `EmojiPreferences::recent`，`catalog()` 里不会有它的条目。
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum EmojiCategory {
    #[default]
    Recent,
    SmileysPeople,
    AnimalsNature,
    FoodDrink,
    Activities,
    TravelPlaces,
    Objects,
    Symbols,
    Flags,
}

impl EmojiCategory {
    pub fn all() -> &'static [EmojiCategory; 9] {
        &[
            Self::Recent,
            Self::SmileysPeople,
            Self::AnimalsNature,
            Self::FoodDrink,
            Self::Activities,
            Self::TravelPlaces,
            Self::Objects,
            Self::Symbols,
            Self::Flags,
        ]
    }

    /// 与目录 JSON 的分类 id 一致（也是 Serde 名）。
    pub fn id(self) -> &'static str {
        match self {
            Self::Recent => "recent",
            Self::SmileysPeople => "smileys_people",
            Self::AnimalsNature => "animals_nature",
            Self::FoodDrink => "food_drink",
            Self::Activities => "activities",
            Self::TravelPlaces => "travel_places",
            Self::Objects => "objects",
            Self::Symbols => "symbols",
            Self::Flags => "flags",
        }
    }

    /// 分类标题（取目录里的英文标题，Recent 为本模块自有文案）。
    pub fn title(self) -> &'static str {
        match self {
            Self::Recent => "Recent",
            Self::SmileysPeople => "Smileys & People",
            Self::AnimalsNature => "Animals & Nature",
            Self::FoodDrink => "Food & Drink",
            Self::Activities => "Activities",
            Self::TravelPlaces => "Travel & Places",
            Self::Objects => "Objects",
            Self::Symbols => "Symbols",
            Self::Flags => "Flags",
        }
    }

    /// 分类栏图标：Telegram.ttf 的私用区字形（Recent 时钟 + Emoji1–8）
    pub fn symbol_glyph(self) -> &'static str {
        match self {
            Self::Recent => "\u{E911}",
            Self::SmileysPeople => "\u{E920}",
            Self::AnimalsNature => "\u{E921}",
            Self::FoodDrink => "\u{E922}",
            Self::Activities => "\u{E923}",
            Self::TravelPlaces => "\u{E924}",
            Self::Objects => "\u{E925}",
            Self::Symbols => "\u{E926}",
            Self::Flags => "\u{E927}",
        }
    }

    /// 分类栏图标（首项为类目代表 glyph）。
    pub fn glyph(self) -> &'static str {
        match self {
            Self::Recent => "🕘",
            Self::SmileysPeople => "😀",
            Self::AnimalsNature => "🐻",
            Self::FoodDrink => "🍔",
            Self::Activities => "⚽",
            Self::TravelPlaces => "🚗",
            Self::Objects => "💡",
            Self::Symbols => "❤️",
            Self::Flags => "🏳️",
        }
    }

    /// 分类在 `all()` 里的下标（0..=8）。
    pub fn index(self) -> usize {
        Self::all()
            .iter()
            .position(|category| *category == self)
            .unwrap_or(0)
    }

    /// 由 id / Serde 名还原；未知 id 返回 `None`。
    pub fn from_id(id: &str) -> Option<Self> {
        Self::all()
            .iter()
            .copied()
            .find(|category| category.id() == id)
    }

    pub fn is_recent(self) -> bool {
        matches!(self, Self::Recent)
    }
}

// ══════════════════════════════════════════════════════════════
// EmojiEntry：目录条目（owned，可直接交给 UI 或跨线程）
// ══════════════════════════════════════════════════════════════

/// 一个 emoji 目录条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmojiEntry {
    /// 原始 glyph（可能含变体选择符 FE0F / ZWJ 序列）
    pub emoji: String,
    /// 英文名（目录里的 name）
    pub name: String,
    /// 空格分隔的关键词（英文 + 中文 + 分类名）
    pub keywords: String,
    /// 是否支持肤色修饰符
    pub skin_tone: bool,
    /// 所属分类（不会是 Recent）
    pub category: EmojiCategory,
}

impl EmojiEntry {
    /// 生成可持久化的引用。
    pub fn as_emoji_ref(&self) -> EmojiRef {
        EmojiRef::Unicode(self.emoji.clone())
    }

    /// 套用肤色；条目本身不支持肤色时原样返回。
    pub fn with_skin_tone(&self, tone: u8) -> String {
        if self.skin_tone {
            with_skin_tone(&self.emoji, tone)
        } else {
            self.emoji.clone()
        }
    }

    /// 多 token AND 匹配（token 必须已小写）。名称 / 关键词 / 分类 / glyph 任一命中即算该 token 命中。
    fn matches_all(&self, tokens: &[String]) -> bool {
        if tokens.is_empty() {
            return true;
        }
        let name = self.name.to_lowercase();
        let keywords = self.keywords.to_lowercase();
        let title = self.category.title().to_lowercase();
        let id = self.category.id();
        tokens.iter().all(|token| {
            let needle = token.as_str();
            self.emoji.contains(needle)
                || name.contains(needle)
                || keywords.contains(needle)
                || title.contains(needle)
                || id.contains(needle)
        })
    }
}

// ══════════════════════════════════════════════════════════════
// 目录解析
// ══════════════════════════════════════════════════════════════

#[derive(serde::Deserialize)]
struct RawCatalog {
    #[serde(default)]
    categories: Vec<RawCategory>,
}

#[derive(serde::Deserialize)]
struct RawCategory {
    #[serde(default)]
    id: String,
    #[serde(default)]
    items: Vec<RawItem>,
}

#[derive(serde::Deserialize)]
struct RawItem {
    #[serde(default)]
    emoji: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    keywords: String,
    #[serde(default)]
    skin_tone: bool,
}

/// 目录（首次调用时解析并缓存；解析失败返回空切片而不是 panic）。
pub fn catalog() -> &'static [EmojiEntry] {
    static CATALOG: OnceLock<Vec<EmojiEntry>> = OnceLock::new();
    CATALOG
        .get_or_init(|| parse_catalog(crate::assets::text("assets/data/emoji-catalog.json")))
        .as_slice()
}

/// 解析目录 JSON，同时做清洗：未知分类 / Recent / 空串 / 控制字符 / 重复 glyph 全部丢弃。
fn parse_catalog(raw: &str) -> Vec<EmojiEntry> {
    let Ok(doc) = serde_json::from_str::<RawCatalog>(raw) else {
        return Vec::new();
    };
    let mut entries = Vec::with_capacity(CATALOG_LEN);
    let mut seen: HashSet<String> = HashSet::with_capacity(CATALOG_LEN);
    for category in doc.categories {
        let Some(kind) = EmojiCategory::from_id(&category.id) else {
            continue;
        };
        if kind.is_recent() {
            continue;
        }
        for item in category.items {
            if !is_renderable(&item.emoji)
                || !is_clean_text(&item.name)
                || !is_clean_text(&item.keywords)
            {
                continue;
            }
            if !seen.insert(item.emoji.clone()) {
                continue;
            }
            entries.push(EmojiEntry {
                emoji: item.emoji,
                name: item.name,
                keywords: item.keywords,
                skin_tone: item.skin_tone,
                category: kind,
            });
        }
    }
    entries
}

/// 非空、无控制字符（emoji 还额外要求不含空白）。
fn is_clean_emoji(emoji: &str) -> bool {
    !emoji.trim().is_empty()
        && !emoji.chars().any(char::is_control)
        && !emoji.chars().any(char::is_whitespace)
}

fn is_clean_text(text: &str) -> bool {
    !text.trim().is_empty() && !text.chars().any(char::is_control)
}

// ══════════════════════════════════════════════════════════════
// 查询
// ══════════════════════════════════════════════════════════════

/// 某个真实分类的全部条目（Recent 返回空）。
pub fn category_entries(category: EmojiCategory) -> Vec<&'static EmojiEntry> {
    if category.is_recent() {
        return Vec::new();
    }
    catalog()
        .iter()
        .filter(|entry| entry.category == category)
        .collect()
}

/// 搜索 emoji。
///
/// - 大小写无关；空白分隔的多个 token 之间是 AND；
/// - 匹配范围：glyph / 英文名 / 关键词（含中文）/ 分类 id 与标题；
/// - 精确 glyph 命中的条目排在最前面（输入 `😀` 时第一篇就是它）；
/// - `category == Some(Recent)` 返回空（最近使用由设置层解析）；
/// - `limit == 0` 表示不截断。
pub fn search(
    query: &str,
    category: Option<EmojiCategory>,
    limit: usize,
) -> Vec<&'static EmojiEntry> {
    let trimmed = query.trim();
    let tokens: Vec<String> = trimmed
        .split_whitespace()
        .map(|token| token.to_lowercase())
        .collect();
    // 单 token 且无空白时，可能是一个 glyph，用于「精确 glyph 优先」。
    let exact = if trimmed.is_empty() || trimmed.split_whitespace().count() != 1 {
        None
    } else {
        Some(trimmed)
    };

    let mut out: Vec<&'static EmojiEntry> = Vec::new();
    let mut seen: HashSet<&'static str> = HashSet::new();
    for entry in catalog() {
        if let Some(wanted) = category {
            if wanted.is_recent() {
                return Vec::new();
            }
            if entry.category != wanted {
                continue;
            }
        }
        if !entry.matches_all(&tokens) {
            continue;
        }
        if !seen.insert(entry.emoji.as_str()) {
            continue;
        }
        out.push(entry);
    }

    if let Some(glyph) = exact {
        // 稳定排序：精确 glyph 在前，其余保持目录原有顺序。
        out.sort_by_key(|entry| entry.emoji != glyph);
    }
    if limit > 0 {
        out.truncate(limit);
    }
    out
}

// ══════════════════════════════════════════════════════════════
// 肤色
// ══════════════════════════════════════════════════════════════

/// 肤色档位 → 修饰符字符（1..=5 → 1F3FB..=1F3FF；0 或越界返回 None）。
pub fn skin_tone_modifier(tone: u8) -> Option<char> {
    if (SKIN_TONE_MIN..=SKIN_TONE_MAX).contains(&tone) {
        char::from_u32(0x1F3FA + u32::from(tone))
    } else {
        None
    }
}

/// 给 emoji 套用肤色（tone 非法时原样返回）。
///
/// 只对基础 emoji 生效：先剥掉已有的肤色修饰符再加新的，避免叠加；
/// 键帽（`1️⃣`）、国旗（区域指示符对）与纯文本原样返回。
pub fn with_skin_tone(emoji: &str, tone: u8) -> String {
    let Some(modifier) = skin_tone_modifier(tone) else {
        return emoji.to_owned();
    };
    let base: String = emoji.chars().filter(|c| !is_skin_tone(*c)).collect();
    let Some(first) = base.chars().next() else {
        return emoji.to_owned();
    };
    if first.is_ascii() || is_regional_indicator(first) {
        return emoji.to_owned();
    }
    let mut out = String::with_capacity(base.len() + modifier.len_utf8());
    out.push(first);
    out.push(modifier);
    out.push_str(&base[first.len_utf8()..]);
    out
}

/// 去掉 emoji 上的肤色修饰符（把「最近使用」里的带肤色项还原成基础 emoji）。
pub fn strip_skin_tone(emoji: &str) -> String {
    emoji.chars().filter(|c| !is_skin_tone(*c)).collect()
}

/// 按 glyph 反查目录条目（最近使用 / 搜索结果判断肤色支持用）。
pub fn find(emoji: &str) -> Option<&'static EmojiEntry> {
    static INDEX: OnceLock<HashMap<&'static str, &'static EmojiEntry>> = OnceLock::new();
    let index = INDEX.get_or_init(|| {
        catalog()
            .iter()
            .map(|entry| (entry.emoji.as_str(), entry))
            .collect()
    });
    index.get(emoji).copied()
}

fn is_skin_tone(c: char) -> bool {
    matches!(c as u32, 0x1F3FB..=0x1F3FF)
}

fn is_regional_indicator(c: char) -> bool {
    matches!(c as u32, 0x1F1E6..=0x1F1FF)
}

// ══════════════════════════════════════════════════════════════
// 测试
// ══════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn catalog_has_expected_size_and_categories() {
        let entries = catalog();
        assert!(
            (1500..CATALOG_LEN).contains(&entries.len()),
            "字体过滤后的目录不应过小或超过原始数据：{}",
            entries.len()
        );

        let mut per_category = Vec::new();
        for category in EmojiCategory::all() {
            if category.is_recent() {
                assert!(category_entries(*category).is_empty());
                continue;
            }
            per_category.push((category.id(), category_entries(*category).len()));
        }
        for (id, count) in &per_category {
            assert!(*count > 0, "分类 {id} 不应为空");
        }
        assert_eq!(
            per_category.iter().map(|(_, n)| n).sum::<usize>(),
            entries.len()
        );

        // 分类顺序 / id / title / glyph / index 相互一致。
        for (index, category) in EmojiCategory::all().iter().enumerate() {
            assert_eq!(category.index(), index);
            assert_eq!(EmojiCategory::from_id(category.id()), Some(*category));
            assert!(!category.title().is_empty());
            assert!(!category.glyph().is_empty());
        }
        assert_eq!(EmojiCategory::from_id("nope"), None);
    }

    #[test]
    fn catalog_entries_are_clean_and_unique() {
        let entries = catalog();
        let mut seen: HashSet<&str> = HashSet::new();
        for entry in entries {
            assert!(
                seen.insert(entry.emoji.as_str()),
                "重复 glyph：{}",
                entry.emoji
            );
            assert!(!entry.emoji.trim().is_empty(), "空 glyph");
            assert!(!entry.emoji.chars().any(char::is_control), "控制字符 glyph");
            assert!(
                !entry.emoji.chars().any(char::is_whitespace),
                "glyph 含空白"
            );
            assert!(!entry.name.trim().is_empty(), "空名称：{}", entry.emoji);
            assert!(!entry.name.chars().any(char::is_control));
            assert!(
                !entry.keywords.trim().is_empty(),
                "空关键词：{}",
                entry.emoji
            );
            assert!(!entry.keywords.chars().any(char::is_control));
            assert!(!entry.category.is_recent());
        }
        assert_eq!(seen.len(), entries.len());
    }

    #[test]
    fn catalog_entries_are_font_renderable() {
        assert!(is_renderable("😀"));
        assert!(is_renderable("👍🏽"));
        assert!(is_renderable("🇨🇳"));
        assert!(!is_renderable("\u{10FFFF}"));
        for entry in catalog() {
            assert!(
                is_renderable(&entry.emoji),
                "不可渲染 glyph：{}",
                entry.emoji
            );
        }
    }

    #[test]
    fn search_english_is_case_insensitive() {
        let lower = search("grinning", None, 20);
        assert!(!lower.is_empty(), "英文名搜索应有结果");
        assert_eq!(lower.first().map(|e| e.emoji.as_str()), Some("😀"));

        let upper = search("GRINNING", None, 20);
        let upper_glyphs: Vec<&str> = upper.iter().map(|e| e.emoji.as_str()).collect();
        let lower_glyphs: Vec<&str> = lower.iter().map(|e| e.emoji.as_str()).collect();
        assert_eq!(upper_glyphs, lower_glyphs, "大小写结果应一致");
    }

    #[test]
    fn search_chinese_keywords() {
        let smiles = search("笑脸", None, 50);
        assert!(!smiles.is_empty(), "中文关键词搜索应有结果");
        assert!(
            smiles.iter().any(|entry| entry.emoji == "😀"),
            "「笑脸」应命中 😀"
        );

        let happy = search("开心", None, 50);
        assert!(!happy.is_empty(), "「开心」应命中");
        for entry in happy {
            let blob = format!(
                "{} {} {}",
                entry.name.to_lowercase(),
                entry.keywords.to_lowercase(),
                entry.category.title().to_lowercase()
            );
            assert!(blob.contains("开心"), "结果必须命中所搜关键词");
        }
    }

    #[test]
    fn search_multi_token_is_and() {
        let results = search("face tears", None, 0);
        assert!(!results.is_empty());
        for entry in &results {
            let blob = format!(
                "{} {}",
                entry.name.to_lowercase(),
                entry.keywords.to_lowercase()
            );
            assert!(blob.contains("face"), "缺少 face：{}", entry.emoji);
            assert!(blob.contains("tears"), "缺少 tears：{}", entry.emoji);
        }

        // 两个 token 分属名称与关键词时必须同时命中，不能退化成 OR。
        let strict = search("grinning 笑哭", None, 0);
        assert!(strict.is_empty(), "不同条目的关键词不应被 OR 组合");
    }

    #[test]
    fn search_exact_glyph_first() {
        let happy = search("😀", None, 10);
        assert_eq!(happy.first().map(|e| e.emoji.as_str()), Some("😀"));

        let rocket = search("🚀", None, 10);
        assert_eq!(rocket.first().map(|e| e.emoji.as_str()), Some("🚀"));
        assert!(!rocket.is_empty());
    }

    #[test]
    fn search_respects_category_and_limit() {
        let flags = search("", Some(EmojiCategory::Flags), 0);
        assert!(!flags.is_empty());
        assert!(flags
            .iter()
            .all(|entry| entry.category == EmojiCategory::Flags));

        let limited = search("", None, 10);
        assert_eq!(limited.len(), 10, "limit 应截断结果");

        assert!(
            search("", Some(EmojiCategory::Recent), 0).is_empty(),
            "Recent 是虚拟分类，目录搜索返回空"
        );
        assert!(search("   ", None, 5).len() == 5, "空白查询等价于全部");
    }

    #[test]
    fn search_results_are_unique() {
        let results = search("face", None, 0);
        assert!(!results.is_empty());
        let unique: HashSet<&str> = results.iter().map(|e| e.emoji.as_str()).collect();
        assert_eq!(unique.len(), results.len());
    }

    #[test]
    fn skin_tone_modifiers_cover_the_range() {
        assert_eq!(skin_tone_modifier(1), Some('\u{1F3FB}'));
        assert_eq!(skin_tone_modifier(5), Some('\u{1F3FF}'));
        assert_eq!(skin_tone_modifier(0), None);
        assert_eq!(skin_tone_modifier(6), None);

        assert_eq!(with_skin_tone("👍", 2), "👍🏼");
        assert_eq!(with_skin_tone("👍", 5), "👍🏿");
        // 非法档位原样返回
        assert_eq!(with_skin_tone("👍", 0), "👍");
        assert_eq!(with_skin_tone("👍", 9), "👍");
        // 已有肤色时替换而不是叠加
        assert_eq!(with_skin_tone("👍🏼", 5), "👍🏿");
        assert_eq!(
            with_skin_tone("👋🏽", 1).chars().count(),
            "👋".chars().count() + 1
        );
    }

    #[test]
    fn entry_with_skin_tone_only_when_supported() {
        let thumbs = catalog()
            .iter()
            .find(|entry| entry.emoji == "👍")
            .expect("目录里应有 👍");
        assert!(thumbs.skin_tone);
        assert_eq!(thumbs.with_skin_tone(3), "👍🏽");

        let grin = catalog()
            .iter()
            .find(|entry| entry.emoji == "😀")
            .expect("目录里应有 😀");
        assert!(!grin.skin_tone);
        assert_eq!(grin.with_skin_tone(3), "😀");

        assert_eq!(thumbs.as_emoji_ref(), EmojiRef::unicode("👍"));
    }

    #[test]
    fn emoji_ref_serde_and_stable_key() {
        let unicode = EmojiRef::unicode("😀");
        let json = serde_json::to_string(&unicode).unwrap();
        assert_eq!(json, r#"{"unicode":"😀"}"#);
        assert_eq!(serde_json::from_str::<EmojiRef>(&json).unwrap(), unicode);

        let custom = EmojiRef::custom(42);
        let json = serde_json::to_string(&custom).unwrap();
        assert_eq!(json, r#"{"custom":42}"#);
        assert_eq!(serde_json::from_str::<EmojiRef>(&json).unwrap(), custom);

        assert_eq!(unicode.key(), "u:😀");
        assert_eq!(custom.key(), "c:42");
        assert_eq!(EmojiRef::from_key("u:😀"), Some(unicode.clone()));
        assert_eq!(EmojiRef::from_key("c:42"), Some(custom.clone()));
        assert_eq!(EmojiRef::from_key("c:0"), None);
        assert_eq!(EmojiRef::from_key("u:"), None);
        assert_eq!(EmojiRef::from_key("x:1"), None);

        assert!(EmojiRef::unicode("😀").is_valid());
        assert!(!EmojiRef::unicode("").is_valid());
        assert!(!EmojiRef::unicode("\u{7}").is_valid());
        assert!(!EmojiRef::custom(0).is_valid());
        assert_eq!(unicode.as_unicode(), Some("😀"));
        assert_eq!(unicode.as_custom(), None);

        // Eq + Hash：可用于去重集合。
        let mut set = HashSet::new();
        set.insert(unicode.clone());
        assert!(set.contains(&EmojiRef::unicode("😀")));
    }
}
