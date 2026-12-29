//! 极简 i18n：语言包 key-value + 本地英文兜底 + 自有文案。
//!
//! 语言包键名统一使用语言包命名（`Language`、`Search` 等），
//! `lng_*` 键：
//! - `assets/lang/unigram-en.json` 是打包的英文兜底（`scripts/fetch-langpack.py` 生成）；
//! - 本地语言包在 `<data_dir>/langpack/<id>.json`：启动只读本地，切换语言时
//!   App 用 `synchronizeLanguagePack` + `getLanguagePackStrings` 在线补齐并写回
//! 离线时继续用已缓存的包
//! - `tr(key, own)` 的优先级：当前本地语言包 → 本地英文 → 调用方自有文案。
//!
//! 这样没有网络 / 语言包还没下载时，语言包 key 至少有英文，不会出现空白；
//! 应用自己的文案仍可直接用中文兜底。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

use intl_pluralrules::{PluralCategory, PluralRuleType, PluralRules};
use serde_json::Value;
use unic_langid::LanguageIdentifier;

/// 「未接翻译键」标记：**只在 debug 构建编译**，release 里不存在这段代码
/// （正式包不带上调试面板、下划线，也不承担任何运行时开销）。
#[cfg(debug_assertions)]
pub mod debug;

use crate::settings::LangPackInfo;

/// TDLib `languagePackStringValuePluralized` 的六种复数形态。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PluralForms {
    pub zero: String,
    pub one: String,
    pub two: String,
    pub few: String,
    pub many: String,
    pub other: String,
}

impl PluralForms {
    /// 按 CLDR 类别取形；该类别未填（TDLib 对不使用的类别给空串）时退回其它形态。
    fn pick(&self, category: PluralCategory) -> &str {
        let candidate = match category {
            PluralCategory::ZERO => &self.zero,
            PluralCategory::ONE => &self.one,
            PluralCategory::TWO => &self.two,
            PluralCategory::FEW => &self.few,
            PluralCategory::MANY => &self.many,
            PluralCategory::OTHER => &self.other,
        };
        if !candidate.is_empty() {
            return candidate;
        }
        self.fallback()
    }

    /// `other` 优先的兜底文本（无数量参数 / 某一形态为空时）。
    fn fallback(&self) -> &str {
        [
            self.other.as_str(),
            self.one.as_str(),
            self.many.as_str(),
            self.few.as_str(),
            self.two.as_str(),
            self.zero.as_str(),
        ]
        .into_iter()
        .find(|text| !text.is_empty())
        .unwrap_or("")
    }

    fn from_tdlib(value: &Value) -> Self {
        let field = |name: &str| {
            value
                .get(name)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        Self {
            zero: field("zero_value"),
            one: field("one_value"),
            two: field("two_value"),
            few: field("few_value"),
            many: field("many_value"),
            other: field("other_value"),
        }
    }
}

/// 一个语言包：`strings` 是可无参取用的兜底文案，`plurals` 保留复数键的完整六形态。
///
/// 与 `tdgram/src/locales/td-en.json` 的 `{ strings, plurals }` 结构一致；
/// 读取旧版纯平面缓存时 `plurals` 为空，仍按旧行为使用 `strings`。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LanguagePack {
    pub strings: HashMap<String, String>,
    pub plurals: HashMap<String, PluralForms>,
}

fn current_pack() -> &'static RwLock<Arc<LanguagePack>> {
    static PACK: OnceLock<RwLock<Arc<LanguagePack>>> = OnceLock::new();
    PACK.get_or_init(|| RwLock::new(Arc::new(LanguagePack::default())))
}

/// 自有文案译文：语义 key（`own.*`）→ 各语言文本；与 TDLib 官方语言包分开。
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default)]
struct OwnTranslations {
    en: String,
    #[serde(rename = "zh-CN")]
    zh_cn: String,
    #[serde(rename = "zh-TW")]
    zh_tw: String,
    ru: String,
}

fn own_table() -> &'static HashMap<String, OwnTranslations> {
    static OWN: OnceLock<HashMap<String, OwnTranslations>> = OnceLock::new();
    OWN.get_or_init(|| {
        serde_json::from_str(crate::assets::text("assets/lang/own.json")).unwrap_or_default()
    })
}

/// 按当前界面语言取自有 key 的译文；没有该语言时走英文，再没有就当作未命中。
fn own_lookup(key: &str) -> Option<String> {
    if !key.starts_with("own.") {
        return None;
    }
    let entry = own_table().get(key)?;
    let locale = current_own_locale().read().ok().and_then(|locale| *locale);
    let text = match locale {
        Some("zh-CN") => &entry.zh_cn,
        Some("zh-TW") => &entry.zh_tw,
        Some("ru") => &entry.ru,
        Some("en") | Some(_) | None => &entry.en,
    };
    (!text.is_empty()).then(|| text.clone())
}

/// 页面里可直接用的 key 查询：当前本地语言包 → 本地英文兜底 → own。
pub fn tr(key: &str, own: &str) -> String {
    if let Ok(pack) = current_pack().read() {
        if let Some(text) = pack.strings.get(key) {
            return text.clone();
        }
    }
    if let Some(text) = bundled_en_pack().strings.get(key) {
        return text.clone();
    }
    if let Some(text) = own_lookup(key) {
        return text;
    }
    // 迁移后的调用点常把 fallback 也写成了显式 key；fallback 不是 key 时仍原样返回。
    direct_translation(own).unwrap_or_else(|| own.to_string())
}

/// 严格查询：当前语言包 → 打包英文 → **None**。
///
/// 与 [tr] 的区别是**没有自有文案兜底**。服务消息的文案必须走这条：缺 key 时由调用方
/// 报错（错误行 + toast + 日志），而不是静默显示一句看起来正常的中文——那种兜底会让
/// 「语言包没拉到 / key 拼错 / 换了 key」全部伪装成正常界面，排查成本极高。
pub fn lookup_exact(key: &str) -> Option<String> {
    if let Ok(pack) = current_pack().read() {
        if let Some(text) = pack.strings.get(key) {
            return Some(text.clone());
        }
    }
    bundled_en_pack().strings.get(key).cloned()
}

/// 显式 key 直查：TDLib 官方 key / own.* 语义 key，不再从中文原文反查。
fn direct_translation(key: &str) -> Option<String> {
    lookup_exact(key).or_else(|| own_lookup(key))
}

fn current_plural_code() -> &'static RwLock<String> {
    static CODE: OnceLock<RwLock<String>> = OnceLock::new();
    CODE.get_or_init(|| RwLock::new("en".to_owned()))
}

/// 语言包 ID → CLDR plural code（zh-hans → zh、pt-br → pt）。TDLib 的
/// `languagePackInfo.plural_code` 也是这个值；内置语言没有该字段时从这里取。
fn plural_code_for_pack(pack_id: &str) -> String {
    pack_id
        .trim()
        .split(['-', '_'])
        .next()
        .filter(|code| !code.is_empty())
        .unwrap_or("en")
        .to_ascii_lowercase()
}

fn plural_category(code: &str, count_text: &str) -> Option<PluralCategory> {
    let langid: LanguageIdentifier = code.parse().ok()?;
    let rules = PluralRules::create(langid, PluralRuleType::CARDINAL).ok()?;
    rules.select(count_text).ok()
}

fn plural_in_pack(
    pack: &LanguagePack,
    key: &str,
    count_text: &str,
    plural_code: &str,
) -> Option<String> {
    if let Some(forms) = pack.plurals.get(key) {
        let text = match plural_category(plural_code, count_text) {
            Some(category) => forms.pick(category),
            None => forms.fallback(),
        };
        if !text.is_empty() {
            return Some(text.to_owned());
        }
    }
    pack.strings
        .get(key)
        .filter(|text| !text.is_empty())
        .cloned()
}

fn select_plural(key: &str, count_text: &str) -> Option<String> {
    let code = current_plural_code()
        .read()
        .ok()
        .map(|code| code.clone())
        .unwrap_or_else(|| "en".to_owned());
    if let Ok(pack) = current_pack().read() {
        if let Some(text) = plural_in_pack(&pack, key, count_text, &code) {
            return Some(text);
        }
    }
    // 当前语言缺这条时走打包英文；此时必须按英文规则选形，
    // 不能拿当前语言（如俄语）的规则去挑英文六形态。
    plural_in_pack(bundled_en_pack(), key, count_text, "en")
}

fn fill_plural_count(template: &str, count_text: &str) -> String {
    template
        .replace("{0}", count_text)
        .replace("{n}", count_text)
}

/// 按当前语言复数规则取形，**不替换占位符**。给还有 `{1}...` 参数的模板用。
pub fn lookup_plural(key: &str, count: i64) -> Option<String> {
    select_plural(key, &count.to_string())
}

/// 按当前语言复数规则取形并替换数量占位符（`{0}` / `{n}`）。
pub fn tr_plural(key: &str, own: &str, count: i64) -> String {
    tr_plural_with_count_text(key, own, &count.to_string())
}

/// 同 [tr_plural]，但显示数量带千分位（对齐 Unigram `Locale.Declension` 的 `N0`）。
///
/// 复数形态仍按原始整数选择，避免格式化后的逗号影响 CLDR 规则。
pub fn tr_plural_grouped(key: &str, own: &str, count: i64) -> String {
    let template = select_plural(key, &count.to_string())
        .or_else(|| direct_translation(own))
        .unwrap_or_else(|| own.to_string());
    fill_plural_count(&template, &group_digits(count.max(0) as u64))
}

fn group_digits(value: u64) -> String {
    let digits = value.to_string();
    let bytes = digits.as_bytes();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, byte) in bytes.iter().enumerate() {
        if index > 0 && (bytes.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(*byte as char);
    }
    out
}

/// 数量文本不一定是整数（例如 "1.5"）：选形和占位符都使用同一段文本。
pub fn tr_plural_with_count_text(key: &str, own: &str, count_text: &str) -> String {
    let template = select_plural(key, count_text)
        .or_else(|| direct_translation(own))
        .unwrap_or_else(|| own.to_string());
    fill_plural_count(&template, count_text)
}

/// 语言包 key 的当前语言译文；缺 key 时返回 key 本身。
///
/// 给「一定有语言包 key、但这里不适合报错」的界面用（弹窗标题 / 按钮：
/// 缺 key 时显示英文原文也好过空白）。服务消息的**文案**必须走
/// [lookup_exact] 并在缺 key 时报错，不要用这个。
pub fn tr_owned(key: &str) -> String {
    if bypassing() {
        return key.to_string();
    }
    lookup_exact(key)
        .or_else(|| own_lookup(key))
        .unwrap_or_else(|| key.to_string())
}

/// 带 `{0}`–`{9}` 占位符的语言包 key：先取译文，再按顺序填入 `args`。
///
/// TDLib 的占位符是 `{0}`、`{1}`…（与 `service::format_placeholders` 同口径），
/// 所以这里只认单字符数字槽位，不做命名参数替换。与 [tr_fmt] 的分工：这条走
/// **语言包 key**，[tr_fmt] 走**中文原文模板**（`{}` 槽位）。
pub fn tr_key_fmt(key: &str, args: &[(&str, &str)]) -> String {
    let mut text = tr_owned(key);
    for (slot, value) in args {
        text = text.replace(&format!("{{{slot}}}"), value);
    }
    text
}

/// 模板 key 先取译文再按 `{}` 顺序填参。
///
/// 模板必须是显式 key（官方 key 或 `own.*`）；译文里的 `{}` 由这里按顺序填充。
/// 具名占位符（`{name}`）直接用 [tr_named]（不要自己 replace，漏改一处就会露出 `{name}`）。
#[track_caller]
pub fn tr_fmt(template: &str, values: &[String]) -> String {
    let mut text = tr_owned(template);
    for value in values {
        let Some(index) = text.find("{}") else {
            break;
        };
        text.replace_range(index..index + 2, value);
    }
    text
}

/// 具名占位符版本：`tr_named("own.appdata.account_not_found_id_2", &[("id", &id.to_string())])`。
#[track_caller]
pub fn tr_named(template: &str, values: &[(&str, &str)]) -> String {
    let mut text = tr_owned(template);
    for (name, value) in values {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

// ── 开发者选项的「整页不翻译」作用域（H9）──────────────────
//
// 开发者页里大量使用的是 kit 控件（button / switch_card / section_header / paragraph…），
// 它们内部都会 tr_owned。与其在页面里逐个换成不翻译的版本，不如在页面入口开一个作用域，
// 让这段时间内的所有翻译查表直接返回原文——语义清晰，也不会漏掉新加的控件。

static BYPASS_DEPTH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// 当前是否处在「不翻译」作用域里（开发者选项）。
fn bypassing() -> bool {
    BYPASS_DEPTH.load(std::sync::atomic::Ordering::Relaxed) > 0
}

/// 在回调期间关闭所有翻译查表：文案原样返回。
///
/// **只允许开发者选项页调用**（见 H9）。不要把正常页面包进来——那会让该页永远不翻译。
/// 因此模块可见性刻意收成 pub(crate)，且只在 debug 构建存在；release 里没有这个函数。
#[cfg(debug_assertions)]
pub(crate) fn without_translation<R>(add: impl FnOnce() -> R) -> R {
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            BYPASS_DEPTH.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    BYPASS_DEPTH.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let _guard = Guard;
    add()
}

/// 显式 key 是否有可用译文（语言包 / 自有译文）。
pub fn has_translation(key: &str) -> bool {
    !key.trim().is_empty() && direct_translation(key).is_some()
}

fn parse_bundle() -> LanguagePack {
    serde_json::from_str::<LanguagePack>(crate::assets::text("assets/lang/unigram-en.json"))
        .unwrap_or_default()
}

fn bundled_en_pack() -> &'static LanguagePack {
    static EN: OnceLock<LanguagePack> = OnceLock::new();
    EN.get_or_init(parse_bundle)
}

/// 读取 scripts/fetch-langpack.py 生成的本地语言包列表（<data_dir>/langpack/packs.json）。
/// 按 id 是否有本地文件标记 is_installed；App 不向 TDLib 发语言请求。
pub fn load_packs(data_dir: &Path) -> Vec<LangPackInfo> {
    let dir = data_dir.join("langpack");
    let Ok(text) = std::fs::read_to_string(dir.join("packs.json")) else {
        return Vec::new();
    };
    let Ok(mut packs) = serde_json::from_str::<Vec<LangPackInfo>>(&text) else {
        return Vec::new();
    };
    for pack in &mut packs {
        pack.is_installed = dir.join(format!("{}.json", pack.id)).exists();
    }
    sort_packs(&mut packs);
    packs
}

/// 读取某个本地语言包（<data_dir>/langpack/<id>.json）。
pub fn load_pack(data_dir: &Path, pack_id: &str) -> Option<LanguagePack> {
    let text = std::fs::read_to_string(pack_path(data_dir, pack_id)).ok()?;
    parse_pack_json(&text)
}

/// 新格式是 `{ strings, plurals }`；旧版缓存是纯 `String` map，读作只有 strings
/// 的旧包（仍能显示字段里的兜底形态，重新联网切换语言后会写回新格式）。
fn parse_pack_json(text: &str) -> Option<LanguagePack> {
    let value: Value = serde_json::from_str(text).ok()?;
    if value.get("strings").is_some() || value.get("plurals").is_some() {
        return serde_json::from_value::<LanguagePack>(value).ok();
    }
    let strings: HashMap<String, String> = serde_json::from_value(value).ok()?;
    Some(LanguagePack {
        strings,
        plurals: HashMap::new(),
    })
}

/// 将打包的英文语言包预填到本地缓存，保证首次离线启动也有可切换语言。
pub fn ensure_bundled_english(data_dir: &Path) -> Result<(), String> {
    let bundle = bundled_en_pack();
    let needs_seed = match load_pack(data_dir, "en") {
        Some(pack) => pack.plurals.is_empty() && !bundle.plurals.is_empty(),
        None => true,
    };
    if !needs_seed {
        return Ok(());
    }
    save_pack(data_dir, "en", bundle)
}

/// 本地语言包文件路径（`<data_dir>/langpack/<id>.json`）。
fn pack_path(data_dir: &Path, pack_id: &str) -> PathBuf {
    data_dir.join("langpack").join(format!("{pack_id}.json"))
}

/// 语言页排序：已缓存（可离线用）的排前面，其余按本地名；保证当前语言与已下载的包
/// 不会埋在几十项之后。登录设置与设置页共用这份顺序，下载完成后会重新排序。
pub(crate) fn sort_packs(packs: &mut [LangPackInfo]) {
    packs.sort_by(|a, b| {
        b.is_installed
            .cmp(&a.is_installed)
            .then_with(|| {
                a.display_name()
                    .to_lowercase()
                    .cmp(&b.display_name().to_lowercase())
            })
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// 把在线拉到的语言包写回 `<data_dir>/langpack/<id>.json`（原子替换）。
pub fn save_pack(data_dir: &Path, pack_id: &str, pack: &LanguagePack) -> Result<(), String> {
    let dir = data_dir.join("langpack");
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建 {} 失败：{e}", dir.display()))?;
    let path = pack_path(data_dir, pack_id);
    let tmp = dir.join(format!(".{pack_id}.json.tmp"));
    let text = serde_json::to_string(pack).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, text).map_err(|e| format!("写 {} 失败：{e}", tmp.display()))?;
    // Windows 的 rename 不能覆盖已存在的目标文件。
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| format!("替换 {} 失败：{e}", path.display()))?;
    }
    std::fs::rename(&tmp, &path).map_err(|e| format!("替换 {} 失败：{e}", path.display()))
}

/// 缓存语言包列表（`<data_dir>/langpack/packs.json`，与 fetch 脚本同格式）。
pub fn save_packs(data_dir: &Path, packs: &[LangPackInfo]) -> Result<(), String> {
    let dir = data_dir.join("langpack");
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建 {} 失败：{e}", dir.display()))?;
    let text = serde_json::to_string_pretty(packs).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("packs.json"), text).map_err(|e| e.to_string())
}

/// TDLib `languagePackString[]` → 语言包（JSON 是唯一实现）。
///
/// ordinary 取原文；pluralized 把六种形态完整放进 `plurals`，同时把
/// other/one/many/few/two/zero 的首个非空形态放进 `strings` 作为无计数兜底。
/// deleted / 空 key 跳过。
pub fn parse_tdlib_strings(strings: &[Value]) -> LanguagePack {
    let mut pack = LanguagePack::default();
    for item in strings {
        let Some(key) = item.get("key").and_then(Value::as_str) else {
            continue;
        };
        if key.is_empty() {
            continue;
        }
        let value = item.get("value");
        let kind = value
            .and_then(|v| v.get("@type"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        match kind {
            "languagePackStringValueOrdinary" => {
                if let Some(text) = value.and_then(|v| v.get("value")).and_then(Value::as_str) {
                    pack.strings.insert(key.to_string(), text.to_string());
                }
            }
            "languagePackStringValuePluralized" => {
                let Some(value) = value else {
                    continue;
                };
                let forms = PluralForms::from_tdlib(value);
                pack.strings
                    .insert(key.to_string(), forms.fallback().to_string());
                pack.plurals.insert(key.to_string(), forms);
            }
            _ => {}
        }
    }
    pack
}

/// `getLocalizationTargetInfo.language_packs` / `languagePackInfo[]` → 语言页列表（JSON 是唯一实现）。
///
/// `is_installed` 由本地文件是否存在决定（TDLib 的字段只表示服务端已同步，
/// 离线可用与否要看 `<data_dir>/langpack/<id>.json`）。
pub fn packs_from_tdlib(list: &[Value], data_dir: &Path) -> Vec<LangPackInfo> {
    let mut packs: Vec<LangPackInfo> = list
        .iter()
        .filter_map(|item| {
            let id = item.get("id").and_then(Value::as_str).unwrap_or_default();
            if id.is_empty() {
                return None;
            }
            Some(LangPackInfo {
                id: id.to_owned(),
                name: item
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                native_name: item
                    .get("native_name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                is_official: item
                    .get("is_official")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                is_beta: item
                    .get("is_beta")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                is_installed: pack_path(data_dir, id).exists(),
                total_string_count: item
                    .get("total_string_count")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
                translated_string_count: item
                    .get("translated_string_count")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
            })
        })
        .collect();
    sort_packs(&mut packs);
    packs
}

/// 没有本地 `packs.json`、也还没拿到 TDLib 列表时的兜底：8 个内置语言。
/// 没有完成度数据（0/0），语言页不显示百分比。
pub fn builtin_packs(data_dir: &Path) -> Vec<LangPackInfo> {
    let mut packs: Vec<LangPackInfo> = crate::settings::LANGUAGES
        .iter()
        .enumerate()
        .map(|(index, (native, _code))| {
            let id = crate::settings::pack_id_for_index(index).to_owned();
            LangPackInfo {
                is_installed: pack_path(data_dir, &id).exists(),
                id,
                name: (*native).to_owned(),
                native_name: (*native).to_owned(),
                is_official: true,
                ..LangPackInfo::default()
            }
        })
        .collect();
    sort_packs(&mut packs);
    packs
}

#[derive(Default)]
pub struct I18n {
    pack: Arc<LanguagePack>,
}

impl I18n {
    pub fn new() -> Self {
        Self::default()
    }

    /// 同步自有文案语言：语言包 id → own.json 代号（zh-hans → zh-CN …），
    /// 同时切换复数规则使用的语言（zh-hans → zh、pt-br → pt）。
    pub fn set_pack_locale(&mut self, pack_id: &str) {
        set_own_locale(own_locale_for_pack(pack_id));
        if let Ok(mut code) = current_plural_code().write() {
            *code = plural_code_for_pack(pack_id);
        }
    }

    /// 用本地语言包覆盖当前语言包（字符串 + 复数六形态）。
    pub fn set_pack(&mut self, pack: LanguagePack) {
        let shared = Arc::new(pack);
        self.pack = Arc::clone(&shared);
        if let Ok(mut current) = current_pack().write() {
            *current = shared;
        }
    }

    /// key 优先当前语言包，其次本地英文，最后调用方自有文案。
    pub fn tr<'a>(&'a self, key: &str, own: &'a str) -> &'a str {
        self.pack
            .strings
            .get(key)
            .map(String::as_str)
            .or_else(|| bundled_en_pack().strings.get(key).map(String::as_str))
            .unwrap_or(own)
    }
}

/// 语言包 id → own.json 的语言代号；没有该语言时返回 None。
pub fn own_locale_for_pack(pack_id: &str) -> Option<&'static str> {
    let id = pack_id.trim().to_lowercase();
    if id.is_empty() {
        return None;
    }
    if id.starts_with("zh-hans") || id == "zh" || id.starts_with("zh-cn") {
        return Some("zh-CN");
    }
    if id.starts_with("zh-hant") || id.starts_with("zh-tw") || id.starts_with("zh-hk") {
        return Some("zh-TW");
    }
    if id == "en" || id.starts_with("en-") {
        return Some("en");
    }
    if id == "ru" || id.starts_with("ru-") {
        return Some("ru");
    }
    None
}

fn current_own_locale() -> &'static RwLock<Option<&'static str>> {
    static LOCALE: OnceLock<RwLock<Option<&'static str>>> = OnceLock::new();
    LOCALE.get_or_init(|| RwLock::new(None))
}

/// 切换语言时同步 own.json 取词语言；None 表示只走语言包 + own.json 的英文。
pub fn set_own_locale(locale: Option<&'static str>) {
    if let Ok(mut current) = current_own_locale().write() {
        *current = locale;
    }
}
