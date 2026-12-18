//! 「未接翻译键」的运行时标记（对应egui debug 模式标记 ID 冲突的思路）。
//!
//! 默认构建零开销：`ENABLED` 是原子 bool，未开启时所有入口只做一次 load 就返回；
//! 整套代码 `#[cfg(debug_assertions)]`，release 里不存在。
//!
//! 标记分两种颜色，区分「该怎么修」：
//! - **红色 = 硬编码**：这句中文就是源码里写死的字面量，压根没走任何翻译链路
//!   （典型是被 `layout_no_wrap` 直接画，或忘了包 `tr_own`）；
//! - **黄色 = 未用 TDLib 键**：翻译链路走通了，但命中的是 `assets/locales` 语言包 / 自有文案表
//! 不是语言包 key——能显示译文，但和语言包文案可能对不上。
//!
//! 判定依据：`assets/lang/i18n-literals.txt`（`python scripts/audit-i18n.py
//! --emit-literals` 生成）收录了源码里全部中文字面量。一句话在表里 → 代码常量；
//! 不在表里 → 用户数据（会话标题、联系人名、消息正文…），**不打标记**。

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// 登记上限：防止长列表 / 循环把内存撑爆。
const MAX_ENTRIES: usize = 600;

static ENABLED: AtomicBool = AtomicBool::new(false);

/// 标记类别。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// 源码里的硬编码，完全没走翻译链路。
    Hardcoded,
    /// 走了翻译链路，但没命中 TDLib/ 语言包 key（落在 包或自有表）。
    NonTdlib,
    /// 命中了 TDLib / 语言包 key——这是**正确**的状态，绿线只是给调试时对照用。
    Tdlib,
}

/// 一条被标记的文案。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingText {
    pub text: String,
    pub location: String,
    pub hits: u32,
    pub kind: Kind,
}

fn table() -> &'static Mutex<HashMap<(String, Kind), MissingText>> {
    static TABLE: OnceLock<Mutex<HashMap<(String, Kind), MissingText>>> = OnceLock::new();
    TABLE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 源码字面量集合（懒加载，第一次用到时建哈希表）。
fn literals() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| {
        crate::assets::text("assets/lang/i18n-literals.txt")
            .lines()
            .filter(|line| !line.is_empty())
            .collect()
    })
}

/// 这句是不是源码里写死的常量（而不是用户数据）。
pub fn is_source_literal(text: &str) -> bool {
    literals().contains(text)
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// 每帧把计数归零（条目保留），让 `hits` 表示「这一屏有几处」。
pub fn begin_frame() {
    if !enabled() {
        return;
    }
    if let Ok(mut map) = table().lock() {
        for item in map.values_mut() {
            item.hits = 0;
        }
    }
}

pub fn clear() {
    if let Ok(mut map) = table().lock() {
        map.clear();
    }
    if let Ok(mut map) = aliases().lock() {
        map.clear();
    }
}

/// 是否含中日韩文字。
///
/// 调用方常常先 `tr()` 翻成英文、再交给 `widgets::text` 做第二次 `tr_own`；
/// 英文串当然查不到中文包，不拦就是满屏误报。
fn has_cjk(text: &str) -> bool {
    text.chars().any(|ch| {
        matches!(ch, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}')
    })
}

/// 登记一条文案。`location` 由 `#[track_caller]` 传入。
///
/// 只有在源码字面量表里的才记：用户数据（会话标题、人名、消息正文）不是翻译问题。
pub fn record(text: &str, location: &str, kind: Kind) {
    if !enabled() || !has_cjk(text) || !is_source_literal(text) {
        return;
    }
    let Ok(mut map) = table().lock() else {
        return;
    };
    let key = (text.to_string(), kind);
    if let Some(item) = map.get_mut(&key) {
        item.hits = item.hits.saturating_add(1);
        aliases()
            .lock()
            .map(|mut map| map.insert(text.to_string(), kind))
            .ok();
        return;
    }
    if map.len() >= MAX_ENTRIES {
        return;
    }
    map.insert(
        key,
        MissingText {
            text: text.to_string(),
            location: location.to_string(),
            hits: 1,
            kind,
        },
    );
}

/// 这句文案（原文或译文）被登记成了哪一类。
pub fn kind_of(text: &str) -> Option<Kind> {
    if !enabled() {
        return None;
    }
    // 页面常见的写法是先 tr_own 再画：绘制出口拿到的是**译文**，
    // 只用原文查表会全线落空（资料页 / 编辑页「没有提示线」就是这个原因）。
    // 所以译文也算别名，查不到原文时按别名返回它来源的类别。
    if let Some(kind) = aliases().lock().ok().and_then(|map| map.get(text).copied()) {
        return Some(kind);
    }
    let map = table().lock().ok()?;
    for kind in [Kind::Hardcoded, Kind::NonTdlib, Kind::Tdlib] {
        if map.contains_key(&(text.to_string(), kind)) {
            return Some(kind);
        }
    }
    None
}

/// 译文 → 该译文来源的文案类别。
fn aliases() -> &'static Mutex<HashMap<String, Kind>> {
    static ALIASES: OnceLock<Mutex<HashMap<String, Kind>>> = OnceLock::new();
    ALIASES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 登记「原文 → 译文」的别名，让绘制出口用译文也能查到类别。
pub fn record_alias(rendered: &str, kind: Kind) {
    if !enabled() || rendered.is_empty() {
        return;
    }
    if let Ok(mut map) = aliases().lock() {
        if map.len() < MAX_ENTRIES * 4 {
            map.insert(rendered.to_string(), kind);
        }
    }
}

/// 汇总快照：硬编码优先，其次按出现次数。
pub fn snapshot() -> Vec<MissingText> {
    let Ok(map) = table().lock() else {
        return Vec::new();
    };
    let mut rows: Vec<MissingText> = map.values().cloned().collect();
    rows.sort_by(|a, b| {
        // 排序：硬编码 → 未用 TDLib 键 → 已用 TDLib 键（绿的只是对照，排最后）。
        let rank = |k: Kind| match k {
            Kind::Hardcoded => 0,
            Kind::NonTdlib => 1,
            Kind::Tdlib => 2,
        };
        rank(a.kind)
            .cmp(&rank(b.kind))
            .then_with(|| b.hits.cmp(&a.hits))
            .then_with(|| a.text.cmp(&b.text))
    });
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 登记表是全局状态：用例串行，避免并行时互相看到对方的条目。
    static LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn records_only_source_literals() {
        let _guard = LOCK.lock().unwrap();
        set_enabled(true);
        clear();

        // 源码里的常量（`settings_appearance_extra` 的预览文案）：登记。
        debug_assert!(is_source_literal("这是他人发来的一条消息预览"));
        record("这是他人发来的一条消息预览", "a.rs:1", Kind::Hardcoded);
        // 用户数据（会话标题）：不登记。
        record("Anna K 的私人会话", "a.rs:2", Kind::Hardcoded);
        // 纯英文：不登记。
        record("Anna K", "a.rs:3", Kind::NonTdlib);

        // 登记表是全局的：其它测试模块（widgets / 页面渲染）也会在 enabled 期间走
        // tr_own 并登记自己的文案，所以这里只断言「我们这两句的结果」，不数总条数。
        assert_eq!(kind_of("这是他人发来的一条消息预览"), Some(Kind::Hardcoded));
        assert_eq!(kind_of("Anna K 的私人会话"), None);
        assert_eq!(kind_of("Anna K"), None);

        clear();
        set_enabled(false);
    }
}
