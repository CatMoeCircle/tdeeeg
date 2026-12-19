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
use std::sync::{OnceLock, RwLock};

use serde_json::Value;

/// 「未接翻译键」标记：**只在 debug 构建编译**，release 里不存在这段代码
/// （正式包不带上调试面板、下划线，也不承担任何运行时开销）。
#[cfg(debug_assertions)]
pub mod debug;

use crate::settings::LangPackInfo;

/// 手写映射分片（assets/lang/keys/<area>.json）。
///
/// 键是**页面里写的中文原文**，值是二选一：
/// - 语言包 key：必须存在于 assets/lang/unigram-en.json（单测与 scripts/check-i18n-keys.py
///   都会校验），用来把「中文原文与语言包译文措辞不同」的文案接回语言包 key，见 AGENTS §7.2；
/// - own:<英文>：语言包没有对应界面时的自有文案（AI / Mini App / 自有功能），
///   等价于往 assets/lang/own-en.json 里加一条，只是按页面分片、方便核对来源。
///
/// 新增文案只改 JSON；错 key、重复映射由脚本与单测拦截。
fn key_shards() -> [(&'static str, &'static str); 7] {
    [
        (
            "message",
            crate::assets::text("assets/lang/keys/message.json"),
        ),
        (
            "settings-account",
            crate::assets::text("assets/lang/keys/settings-account.json"),
        ),
        (
            "settings-misc",
            crate::assets::text("assets/lang/keys/settings-misc.json"),
        ),
        (
            "profile",
            crate::assets::text("assets/lang/keys/profile.json"),
        ),
        (
            "overlays",
            crate::assets::text("assets/lang/keys/overlays.json"),
        ),
        ("shell", crate::assets::text("assets/lang/keys/shell.json")),
        (
            "appdata",
            crate::assets::text("assets/lang/keys/appdata.json"),
        ),
    ]
}

/// 分片合并结果：（中文原文 → 语言包 key，中文原文 → 自有英文）。
fn extra_mappings() -> &'static (HashMap<String, String>, HashMap<String, String>) {
    static MAPS: OnceLock<(HashMap<String, String>, HashMap<String, String>)> = OnceLock::new();
    MAPS.get_or_init(|| {
        let mut keys = HashMap::new();
        let mut own = HashMap::new();
        for (_area, json) in key_shards() {
            let Ok(map) = serde_json::from_str::<HashMap<String, String>>(json) else {
                continue;
            };
            for (source, target) in map {
                if let Some(english) = target.strip_prefix("own:") {
                    own.insert(source, english.to_string());
                } else if !target.trim().is_empty() {
                    keys.insert(source, target);
                }
            }
        }
        (keys, own)
    })
}

fn current_pack() -> &'static RwLock<HashMap<String, String>> {
    static PACK: OnceLock<RwLock<HashMap<String, String>>> = OnceLock::new();
    PACK.get_or_init(|| RwLock::new(HashMap::new()))
}

fn zh_to_key() -> &'static HashMap<String, String> {
    static MAP: OnceLock<HashMap<String, String>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut map: HashMap<String, String> =
            serde_json::from_str(crate::assets::text("assets/lang/zh-to-key.json"))
                .unwrap_or_default();
        // 手写分片优先：分片是逐条核对过的「这个界面用这个 key」，
        // 生成表只是中文原文反查（同一个中文在别的界面可能对应另一个 key）。
        // own: 条目还要把生成表里的旧映射删掉，否则会先命中语言包 key、轮不到自有英文。
        let extra = extra_mappings();
        for source in extra.1.keys() {
            map.remove(source);
        }
        for (source, key) in &extra.0 {
            map.insert(source.clone(), key.clone());
        }
        map
    })
}

/// 页面里可直接用的 key 查询：当前本地语言包 → 本地英文兜底 → own。
pub fn tr(key: &str, own: &str) -> String {
    if let Ok(pack) = current_pack().read() {
        if let Some(text) = pack.get(key) {
            return text.clone();
        }
    }
    bundled_en()
        .get(key)
        .cloned()
        .unwrap_or_else(|| own.to_owned())
}

/// 严格查询：当前语言包 → 打包英文 → **None**。
///
/// 与 [tr] 的区别是**没有自有文案兜底**。服务消息的文案必须走这条：缺 key 时由调用方
/// 报错（错误行 + toast + 日志），而不是静默显示一句看起来正常的中文——那种兜底会让
/// 「语言包没拉到 / key 拼错 / 换了 key」全部伪装成正常界面，排查成本极高。
pub fn lookup_exact(key: &str) -> Option<String> {
    if let Ok(pack) = current_pack().read() {
        if let Some(text) = pack.get(key) {
            return Some(text.clone());
        }
    }
    bundled_en().get(key).cloned()
}

/// 语言包 key 的当前语言译文；缺 key 时返回 key 本身。
///
/// 给「一定有语言包 key、但这里不适合报错」的界面用（弹窗标题 / 按钮：
/// 缺 key 时显示英文原文也好过空白）。服务消息的**文案**必须走
/// [lookup_exact] 并在缺 key 时报错，不要用这个。
pub fn tr_owned(key: &str) -> String {
    lookup_exact(key).unwrap_or_else(|| key.to_owned())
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

/// 复数资源条目（TDLib `languagePackStringValuePluralized`）的通用取用。
///
/// 语言包把条目折叠在基键下（`Days` / `Weeks` / `StarsCount`，不带 `_one` / `_other`），
/// 数量占位符在打包英文 / 缓存语言包里是 `{0}`，TDLib 直连回来的原始值是 `{n}`；
/// 两种都填。缓存只保留一个复数形式，`count == 1` 时把英文词尾的 `s` 去掉。
pub fn tr_declension(key: &str, own: &str, count: i64) -> String {
    let text = tr(key, own)
        .replace("{0}", &count.to_string())
        .replace("{n}", &count.to_string());
    if count == 1 && text.ends_with('s') && !text.ends_with("ss") {
        return text[..text.len() - 1].to_owned();
    }
    text
}

/// 模板串先取译文再填参：`tr_fmt("代理延迟 {} ms", &[seconds.to_string()])`。
///
/// `tr_own` 是精确查表，`format!("{} 个活跃", n)` 出来的成品串永远匹配不上；模板必须以
/// **原文**过一遍翻译表，再替换 `{}`。具名占位符（`{name}`）直接用
/// [tr_named]（不要自己 replace，漏改一处就会露出 `{name}`）。
#[track_caller]
pub fn tr_fmt(template: &str, values: &[String]) -> String {
    let mut text = tr_text(template);
    for value in values {
        let Some(index) = text.find("{}") else {
            break;
        };
        text.replace_range(index..index + 2, value);
    }
    text
}

/// 具名占位符版本：`tr_named("账户不存在: {id}", &[("id", &id.to_string())])`。
#[track_caller]
pub fn tr_named(template: &str, values: &[(&str, &str)]) -> String {
    let mut text = tr_text(template);
    for (name, value) in values {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

/// 少数页面的自有标题在 TDLib zh-hans 里不是完全同名，补一层显式映射。
fn explicit_key(text: &str) -> Option<&'static str> {
    match text {
        "设置" => Some("Settings"),
        "下一步" => Some("Next"),
        "搜索" => Some("Search"),
        "编辑资料" => Some("EditProfile"),
        "网络和代理" => Some("ProxySettings"),
        "文件夹" => Some("Filters"),
        "设备" => Some("Devices"),
        "翻译" => Some("TranslateMessages"),
        "我的 Stars" => Some("MenuTelegramStars"),
        "Gram 收入" => Some("GramEarnings"),
        "对话壁纸" => Some("ChatWallpaper"),
        "存储占用" => Some("StorageUsage"),
        "钱包" => Some("WalletTitle"),
        // 下载管理器里「本地副本被删掉」的状态
        // FileDownloadCell）没有这个状态，按 §7.2「 无对应界面时使用自有 key」
        // 登记为自有 key（英文值见 OWN_EN）。
        "该文件已被删除" => Some("own.downloads.file_deleted"),
        // 私密聊天空会话介绍（没有对应界面文案：ChatView 对 secret chat 不画空态
        // 底部只有 Pending / Closed 两种状态条文案）：按 §7.2「 无对应界面时使用
        // 自有 key」登记。右侧是**自有** key（own.secret_chat.*）
        // 英文值见 OWN_EN —— 切英文时不会露出中文。
        "此对话已端到端加密，只有您和对方可以阅读。" => {
            Some("own.secret_chat.e2e")
        }
        "消息仅保存在您和对方的设备上，不经过云端。" => {
            Some("own.secret_chat.local")
        }
        "在资料页可以查看加密密钥，并设置阅后即焚计时器。" => {
            Some("own.secret_chat.manage")
        }
        _ => None,
    }
}

// ── 开发者选项的「整页不翻译」作用域（H9）──────────────────
//
// 开发者页里大量使用的是 kit 控件（button / switch_card / section_header / paragraph…），
// 它们内部都会 tr_own。与其在页面里逐个换成不翻译的版本，不如在页面入口开一个作用域，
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

/// 把自有中文文案映射到 TDLib/ key，再按当前语言输出。
/// 精确命中才替换；未命中的自有文案原样保留。
#[track_caller]
pub fn tr_own(text: &str) -> String {
    if bypassing() {
        return text.to_string();
    }
    #[cfg(debug_assertions)]
    let caller = std::panic::Location::caller().to_string();
    let key = explicit_key(text).or_else(|| zh_to_key().get(text).map(String::as_str));
    if let Some(key) = key {
        // 自有 key（`own.*`）：语言包 / 打包英文里都没有条目，直接走自有译文表。
        // 不能落到下面的 `tr(key, text)`——那会把中文原文当成「打包英文兜底」原样返回，
        // 切到英文时界面就露出中文。
        if key.starts_with("own.") {
            let rendered = own_localized(key, text);
            #[cfg(debug_assertions)]
            debug::record_alias(&rendered, debug::Kind::NonTdlib);
            return rendered;
        }
        let translated = tr(key, text);
        if translated != text {
            // 绿色：命中了 TDLib / 语言包 key（正确状态，仅调试对照用）。
            #[cfg(debug_assertions)]
            {
                debug::record(text, &caller, debug::Kind::Tdlib);
                debug::record_alias(&translated, debug::Kind::Tdlib);
            }
            return translated;
        }
    }
    // 没有对应key 的自有文案：语言包反查（译文完全一致）。
    if let Some(translated) = web_translate(text) {
        // 黄色：能显示译文，但没走 TDLib 语言包 key（落在 语言包）。
        #[cfg(debug_assertions)]
        {
            debug::record(text, &caller, debug::Kind::NonTdlib);
            debug::record_alias(&translated, debug::Kind::NonTdlib);
        }
        return translated;
    }
    match own_by_text(text) {
        Some(translated) => {
            #[cfg(debug_assertions)]
            {
                debug::record(text, &caller, debug::Kind::NonTdlib);
                debug::record_alias(&translated, debug::Kind::NonTdlib);
            }
            translated
        }
        None => {
            // 三层全落空：这里要分「硬编码」还是「有译文但当前语言短路了」。
            // own_by_text 在中文界面下会直接返回 None（中文不需要译文），
            // 所以颜色判定走与语言无关的 has_non_tdlib_text。
            #[cfg(debug_assertions)]
            debug::record(
                text,
                &caller,
                if has_non_tdlib_text(text) {
                    debug::Kind::NonTdlib
                } else {
                    debug::Kind::Hardcoded
                },
            );
            text.to_owned()
        }
    }
}

/// 文案 → 当前语言译文（key 优先，其次中文原文反查，最后 `assets/locales` 语言包）。
///
/// 与 [tr_own] 的区别：返回 **Option**，未命中就是 None，调用方自己决定兜底。
/// 给「带占位符的模板」用：先用函数指针/内联表拿到模板原文，再交给它按当前语言取译文，
/// 最后才 `format!` 填参数——不能用渲染后的「12 个下载中」去查表，那样永远查不到。
#[track_caller]
pub fn lookup_text(text: &str) -> Option<String> {
    #[cfg(debug_assertions)]
    let caller = std::panic::Location::caller().to_string();
    if text.trim().is_empty() {
        return None;
    }
    let key = explicit_key(text).or_else(|| zh_to_key().get(text).map(String::as_str));
    if let Some(key) = key {
        if key.starts_with("own.") {
            return Some(own_localized(key, text));
        }
        let translated = tr(key, text);
        if translated != text {
            #[cfg(debug_assertions)]
            debug::record(text, &caller, debug::Kind::Tdlib);
            return Some(translated);
        }
    }
    // 命中 包 / 自有表都算「没用 TDLib key」：debug 下标记成黄色。
    if let Some(translated) = web_translate(text).or_else(|| own_by_text(text)) {
        #[cfg(debug_assertions)]
        debug::record(text, &caller, debug::Kind::NonTdlib);
        return Some(translated);
    }
    // 中文界面下 own_by_text 会短路；有表项的仍算黄色（未用 TDLib 键），否则红色。
    #[cfg(debug_assertions)]
    if has_non_tdlib_text(text) {
        debug::record(text, &caller, debug::Kind::NonTdlib);
    } else {
        debug::record(text, &caller, debug::Kind::Hardcoded);
    }
    None
}

/// 这句文案**有没有** 语言包或自有表的条目——与当前界面语言无关。
///
/// `tr_text` / `own_by_text` 在中文界面下会直接短路（中文不需要译文），所以不能用它们
/// 判断"到底有没有 key"。调试标记要的正是这个与语言无关的事实：有 → 黄色（走了翻译但
/// 不是 TDLib 语言包 key），没有 → 红色（源码硬编码）。
///
/// 这句文案有没有可用的翻译（语言包 key / `assets/locales` 语言包 / 自有表）——**不登记调试标记**。
///
/// 给「同一个出口既画界面标签、也画用户数据」的绘制 helper 用：只有确实有译文的才过
/// `tr_own`，避免把用户昵称 / 群名误翻，也不会在调试面板里把用户数据标成硬编码。
pub fn has_translation(text: &str) -> bool {
    if text.trim().is_empty() {
        return false;
    }
    if explicit_key(text).is_some() || zh_to_key().contains_key(text) {
        return true;
    }
    if web_locales().reverse.contains_key(text) {
        return true;
    }
    own_text_table().contains_key(text)
}

pub fn has_non_tdlib_text(text: &str) -> bool {
    if web_locales().reverse.contains_key(text) {
        return true;
    }
    own_text_table().contains_key(text)
}

/// [lookup_text] 的非 Option 版本：未命中时返回原文。
///
/// 未命中时（仅 debug 构建）登记到 [debug] 表，UI 上给这段文案画标记。
#[track_caller]
pub fn tr_text(text: &str) -> String {
    if bypassing() {
        return text.to_string();
    }
    match lookup_text(text) {
        Some(translated) => translated,
        None => {
            #[cfg(debug_assertions)]
            debug::record(
                text,
                std::panic::Location::caller().to_string().as_str(),
                debug::Kind::Hardcoded,
            );
            text.to_string()
        }
    }
}

fn parse_bundle() -> HashMap<String, String> {
    serde_json::from_str::<HashMap<String, String>>(crate::assets::text(
        "assets/lang/unigram-en.json",
    ))
    .unwrap_or_default()
}

fn bundled_en() -> &'static HashMap<String, String> {
    static EN: OnceLock<HashMap<String, String>> = OnceLock::new();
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
pub fn load_pack(data_dir: &Path, pack_id: &str) -> Option<HashMap<String, String>> {
    let text = std::fs::read_to_string(pack_path(data_dir, pack_id)).ok()?;
    serde_json::from_str::<HashMap<String, String>>(&text).ok()
}

/// 将打包的语言包英文语言包预填到本地缓存，保证首次离线启动也有可切换语言。
pub fn ensure_bundled_english(data_dir: &Path) -> Result<(), String> {
    if pack_path(data_dir, "en").exists() {
        return Ok(());
    }
    save_pack(data_dir, "en", bundled_en())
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
pub fn save_pack(
    data_dir: &Path,
    pack_id: &str,
    strings: &HashMap<String, String>,
) -> Result<(), String> {
    let dir = data_dir.join("langpack");
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建 {} 失败：{e}", dir.display()))?;
    let path = pack_path(data_dir, pack_id);
    let tmp = dir.join(format!(".{pack_id}.json.tmp"));
    let text = serde_json::to_string(strings).map_err(|e| e.to_string())?;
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

/// TDLib `languagePackString[]` → 扁平 key-value（JSON 是唯一实现）。
///
/// 与 `scripts/fetch-langpack.py::flatten` 保持一致：ordinary 取原文，pluralized
/// 取 other/one/many/few/two/zero 中的第一个值（没有复数参数时当单数用），
/// deleted / 空 key 跳过。
pub fn parse_tdlib_strings(strings: &[Value]) -> HashMap<String, String> {
    let mut out = HashMap::new();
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
                    out.insert(key.to_owned(), text.to_owned());
                }
            }
            "languagePackStringValuePluralized" => {
                let text = [
                    "other_value",
                    "one_value",
                    "many_value",
                    "few_value",
                    "two_value",
                    "zero_value",
                ]
                .iter()
                .find_map(|field| value.and_then(|v| v.get(*field)).and_then(Value::as_str))
                .unwrap_or_default();
                out.insert(key.to_owned(), text.to_owned());
            }
            _ => {}
        }
    }
    out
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
    pack: HashMap<String, String>,
}

impl I18n {
    pub fn new() -> Self {
        Self::default()
    }

    /// 同步文案层：语言包 id → `assets/locales` 代号（zh-hans → zh-CN …）。
    ///
    /// 每次 `set_pack_strings` 之后调用；没有该语言时传 None（只用语言包与自有表）。
    pub fn set_pack_locale(&mut self, pack_id: &str) {
        set_web_locale(web_locale_for_pack(pack_id));
    }

    /// 用本地语言包（scripts/fetch-langpack.py 落盘）覆盖语言包 key。
    pub fn set_pack_strings(&mut self, strings: HashMap<String, String>) {
        self.pack = strings.clone();
        if let Ok(mut current) = current_pack().write() {
            *current = strings;
        }
    }

    /// key 优先当前语言包，其次本地英文，最后调用方自有文案。
    pub fn tr<'a>(&'a self, key: &str, own: &'a str) -> &'a str {
        self.pack
            .get(key)
            .map(String::as_str)
            .or_else(|| bundled_en().get(key).map(String::as_str))
            .unwrap_or(own)
    }
}

// ── 语言包（文案与翻译）────────────────
//
// // 键名保持一致（`language.desc`、`settings.title`…）。
// 所以按 zh-CN 的值反查 key 就能拿到保持一致的译文，切换语言时立即生效。
// 这是 语言包 key（`lng_*` / `Language`）覆盖不到的「自有文案」那一层。

fn web_locale_tables() -> [(&'static str, &'static str); 4] {
    [
        ("en", crate::assets::text("assets/locales/en.json")),
        ("zh-CN", crate::assets::text("assets/locales/zh-CN.json")),
        ("zh-TW", crate::assets::text("assets/locales/zh-TW.json")),
        ("ru", crate::assets::text("assets/locales/ru.json")),
    ]
}

/// 功能分片文案（只补缺失键）：9 个功能 × 4 种语言。
fn web_feature_shards() -> [(&'static str, &'static str); 36] {
    [
        (
            "en",
            crate::assets::text("assets/locales/features/boostPage.en.json"),
        ),
        (
            "zh-CN",
            crate::assets::text("assets/locales/features/boostPage.zh-CN.json"),
        ),
        (
            "zh-TW",
            crate::assets::text("assets/locales/features/boostPage.zh-TW.json"),
        ),
        (
            "ru",
            crate::assets::text("assets/locales/features/boostPage.ru.json"),
        ),
        (
            "en",
            crate::assets::text("assets/locales/features/inlineBots.en.json"),
        ),
        (
            "zh-CN",
            crate::assets::text("assets/locales/features/inlineBots.zh-CN.json"),
        ),
        (
            "zh-TW",
            crate::assets::text("assets/locales/features/inlineBots.zh-TW.json"),
        ),
        (
            "ru",
            crate::assets::text("assets/locales/features/inlineBots.ru.json"),
        ),
        (
            "en",
            crate::assets::text("assets/locales/features/inviteLinkEdit.en.json"),
        ),
        (
            "zh-CN",
            crate::assets::text("assets/locales/features/inviteLinkEdit.zh-CN.json"),
        ),
        (
            "zh-TW",
            crate::assets::text("assets/locales/features/inviteLinkEdit.zh-TW.json"),
        ),
        (
            "ru",
            crate::assets::text("assets/locales/features/inviteLinkEdit.ru.json"),
        ),
        (
            "en",
            crate::assets::text("assets/locales/features/locationShare.en.json"),
        ),
        (
            "zh-CN",
            crate::assets::text("assets/locales/features/locationShare.zh-CN.json"),
        ),
        (
            "zh-TW",
            crate::assets::text("assets/locales/features/locationShare.zh-TW.json"),
        ),
        (
            "ru",
            crate::assets::text("assets/locales/features/locationShare.ru.json"),
        ),
        (
            "en",
            crate::assets::text("assets/locales/features/nav.en.json"),
        ),
        (
            "zh-CN",
            crate::assets::text("assets/locales/features/nav.zh-CN.json"),
        ),
        (
            "zh-TW",
            crate::assets::text("assets/locales/features/nav.zh-TW.json"),
        ),
        (
            "ru",
            crate::assets::text("assets/locales/features/nav.ru.json"),
        ),
        (
            "en",
            crate::assets::text("assets/locales/features/secretChatCreate.en.json"),
        ),
        (
            "zh-CN",
            crate::assets::text("assets/locales/features/secretChatCreate.zh-CN.json"),
        ),
        (
            "zh-TW",
            crate::assets::text("assets/locales/features/secretChatCreate.zh-TW.json"),
        ),
        (
            "ru",
            crate::assets::text("assets/locales/features/secretChatCreate.ru.json"),
        ),
        (
            "en",
            crate::assets::text("assets/locales/features/starsGram.en.json"),
        ),
        (
            "zh-CN",
            crate::assets::text("assets/locales/features/starsGram.zh-CN.json"),
        ),
        (
            "zh-TW",
            crate::assets::text("assets/locales/features/starsGram.zh-TW.json"),
        ),
        (
            "ru",
            crate::assets::text("assets/locales/features/starsGram.ru.json"),
        ),
        (
            "en",
            crate::assets::text("assets/locales/features/statsPage.en.json"),
        ),
        (
            "zh-CN",
            crate::assets::text("assets/locales/features/statsPage.zh-CN.json"),
        ),
        (
            "zh-TW",
            crate::assets::text("assets/locales/features/statsPage.zh-TW.json"),
        ),
        (
            "ru",
            crate::assets::text("assets/locales/features/statsPage.ru.json"),
        ),
        (
            "en",
            crate::assets::text("assets/locales/features/walletPage.en.json"),
        ),
        (
            "zh-CN",
            crate::assets::text("assets/locales/features/walletPage.zh-CN.json"),
        ),
        (
            "zh-TW",
            crate::assets::text("assets/locales/features/walletPage.zh-TW.json"),
        ),
        (
            "ru",
            crate::assets::text("assets/locales/features/walletPage.ru.json"),
        ),
    ]
}

#[derive(Default)]
struct WebLocales {
    /// 语言 -> (点分 key -> 文案)
    tables: HashMap<&'static str, HashMap<String, String>>,
    /// zh-CN 原文 -> key（把中文文案反查到 的 key）
    reverse: HashMap<String, String>,
}

fn flatten_json(value: &Value, prefix: &str, out: &mut HashMap<String, String>) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                let key = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                flatten_json(value, &key, out);
            }
        }
        Value::String(text) => {
            out.insert(prefix.to_owned(), text.clone());
        }
        _ => {}
    }
}

/// 解析 vue-i18n 的链接文案（`"@:lng_xxx"` → 同语言 / 英文表里的同名 key）。
fn resolve_links(table: &mut HashMap<String, String>, en: &HashMap<String, String>) {
    let linked: Vec<(String, String)> = table
        .iter()
        .filter_map(|(key, value)| {
            value
                .strip_prefix("@:")
                .map(|target| (key.clone(), target.to_owned()))
        })
        .collect();
    for (key, target) in linked {
        // 只替换能解析到的链接；解析不到（如指向）留到查询时按当前语言包取。
        if let Some(text) = table.get(&target).or_else(|| en.get(&target)).cloned() {
            if !text.is_empty() && !text.starts_with("@:") {
                table.insert(key, text);
            }
        }
    }
}

fn web_locales() -> &'static WebLocales {
    static WEB: OnceLock<WebLocales> = OnceLock::new();
    WEB.get_or_init(|| {
        let mut tables: HashMap<&'static str, HashMap<String, String>> = HashMap::new();
        for (locale, json) in web_locale_tables() {
            let Ok(value) = serde_json::from_str::<Value>(json) else {
                continue;
            };
            let mut table = HashMap::new();
            flatten_json(&value, "", &mut table);
            tables.insert(locale, table);
        }
        for (locale, json) in web_feature_shards() {
            let Ok(value) = serde_json::from_str::<Value>(json) else {
                continue;
            };
            let mut shard = HashMap::new();
            flatten_json(&value, "", &mut shard);
            let table = tables.entry(locale).or_default();
            // 分片只补缺失键，主包永远优先。
            for (key, text) in shard {
                table.entry(key).or_insert(text);
            }
        }
        let en = tables.get("en").cloned().unwrap_or_default();
        for locale in ["en", "zh-CN", "zh-TW", "ru"] {
            if let Some(table) = tables.get_mut(locale) {
                resolve_links(table, &en);
            }
        }
        let mut reverse = HashMap::new();
        if let Some(table) = tables.get("zh-CN") {
            for (key, text) in table {
                if text.is_empty() || text.len() > 160 || text.starts_with("@:") {
                    continue;
                }
                reverse.entry(text.clone()).or_insert_with(|| key.clone());
            }
        }
        WebLocales { tables, reverse }
    })
}

/// 语言包 id → 语言包代号；没有该语言时返回 None（继续走）。
pub fn web_locale_for_pack(pack_id: &str) -> Option<&'static str> {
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

fn current_web_locale() -> &'static RwLock<Option<&'static str>> {
    static LOCALE: OnceLock<RwLock<Option<&'static str>>> = OnceLock::new();
    LOCALE.get_or_init(|| RwLock::new(None))
}

/// 切换语言时同步文案层（None = 该语言没有 `assets/locales` 译文，只用语言包与自有表）。
pub fn set_web_locale(locale: Option<&'static str>) {
    if let Ok(mut current) = current_web_locale().write() {
        *current = locale;
    }
}

/// 当前语言 → 英文 → own。
pub fn web(key: &str, own: &str) -> String {
    if bypassing() {
        return own.to_string();
    }
    let locales = web_locales();
    let locale = current_web_locale()
        .read()
        .ok()
        .and_then(|locale| *locale)
        .unwrap_or("zh-CN");
    let text = locales
        .tables
        .get(locale)
        .and_then(|table| table.get(key))
        .filter(|text| !text.is_empty())
        .or_else(|| locales.tables.get("en").and_then(|table| table.get(key)))
        .cloned()
        .unwrap_or_else(|| own.to_owned());
    // `"@:lng_xxx"` 链接：指向语言包 key，交给当前语言包解析。
    match text.strip_prefix("@:") {
        Some(target) => tr(target, own),
        None => text,
    }
}

/// 带占位符的文案：`web_fmt("language.switched", "已切换到 {name}", &[("name", name)])`。
pub fn web_fmt(key: &str, own: &str, args: &[(&str, &str)]) -> String {
    let mut text = web(key, own);
    for (name, value) in args {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

/// 自有文案（没有对应界面时使用，见 §7.2）的译文表：自有 key → 英文。
///
/// 中文原文由调用方作为 own 传入，这张表只补其它语言；key 命名统一 `own.<页面>.<用途>`。
const OWN_EN: &[(&str, &str)] = &[
    (
        "own.secret_chat.e2e",
        "This chat is end-to-end encrypted. Only you and the other person can read its messages.",
    ),
    (
        "own.secret_chat.local",
        "Messages are stored only on your and their devices, not in the cloud.",
    ),
    (
        "own.secret_chat.manage",
        "You can view the encryption key and set a self-destruct timer in the profile.",
    ),
    ("own.downloads.file_deleted", "This file was deleted"),
];

/// 自有文案表（`assets/lang/own-en.json`，中文原文 → 英文）。
///
/// 语言包与 `assets/locales` 都没有的自有文案放这里：页面照常传中文原文，`tr_own`
/// 在语言包 / `assets/locales` 两层都落空后查这张表，切英文时不会露出中文。
/// 新增条目只改 JSON，不用动代码。

fn own_text_table() -> &'static HashMap<String, String> {
    static TABLE: OnceLock<HashMap<String, String>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table: HashMap<String, String> =
            serde_json::from_str(crate::assets::text("assets/lang/own-en.json"))
                .unwrap_or_default();
        for (source, english) in &extra_mappings().1 {
            table
                .entry(source.clone())
                .or_insert_with(|| english.clone());
        }
        table
    })
}

fn own_by_text(text: &str) -> Option<String> {
    let table = own_text_table();
    let locale = current_web_locale().read().ok().and_then(|locale| *locale);
    // 只有明确切到非中文语言时才用自有英文表：语言包还没加载（None）与中文包一致，
    // 保持中文原文——否则启动瞬间 / 单测环境会突然冒出英文，与 tr_own 既有行为也不符。
    match locale {
        Some("zh-CN") | Some("zh-TW") | None => return None,
        _ => {}
    }
    table.get(text).filter(|value| !value.is_empty()).cloned()
}

/// 自有 key 按当前界面语言取译文：中文语言包（zh-hans / zh-hant）沿用调用方的中文原文；
/// 其它语言（含语言包还没加载时的 None）用 [OWN_EN]，与语言包 key 的「打包英文兜底」一致。
fn own_localized(key: &str, own: &str) -> String {
    let locale = current_web_locale().read().ok().and_then(|locale| *locale);
    if matches!(locale, Some("zh-CN") | Some("zh-TW")) {
        return own.to_string();
    }
    OWN_EN
        .iter()
        .find(|(candidate, _)| *candidate == key)
        .map(|(_, text)| (*text).to_string())
        .unwrap_or_else(|| own.to_string())
}

/// 中文原文 → key → 当前语言译文；没有对应key 时返回 None。
fn web_translate(text: &str) -> Option<String> {
    let locale = current_web_locale()
        .read()
        .ok()
        .and_then(|locale| *locale)?;
    let locales = web_locales();
    let key = locales.reverse.get(text)?;
    let translated = locales
        .tables
        .get(locale)
        .and_then(|table| table.get(key))
        .or_else(|| locales.tables.get("en").and_then(|table| table.get(key)))?;
    if translated.is_empty() || translated == text {
        return None;
    }
    Some(translated.clone())
}
#[cfg(test)]
mod tests {
    use super::*;

    /// 文案层与 tr_own 是全局状态：改 locale 的用例必须串行，否则 cargo test 并行时互相污染。
    static LOCALE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn bundled_english_falls_back() {
        let i18n = I18n::new();
        assert_eq!(i18n.tr("Language", "语言"), "Language");
        assert_eq!(i18n.tr("missing.key", "自有文案"), "自有文案");
    }

    #[test]
    fn pack_overrides_bundled_english() {
        let mut i18n = I18n::new();
        i18n.set_pack_strings(HashMap::from([("Language".to_owned(), "语言".to_owned())]));
        assert_eq!(i18n.tr("Language", "x"), "语言");
    }

    #[test]
    fn chinese_label_maps_to_unigram_key() {
        let _guard = LOCALE_LOCK.lock().unwrap();
        set_web_locale(None);
        // zh-to-key.json 由 fetch-langpack.py 从 TDLib zh-hans 包生成。
        assert_eq!(tr_own("搜索"), "Search");
        assert_eq!(tr_own("自有文案不在语言包里"), "自有文案不在语言包里");
    }

    /// 开发者选项的「整页不翻译」作用域（H9）：作用域内查到 key 也不翻，出来后恢复。
    ///
    /// `without_translation` 本身只在 debug 构建存在，所以这个用例也要跟着 cfg。
    #[cfg(debug_assertions)]
    #[test]
    fn without_translation_scope_returns_raw_text() {
        let _guard = LOCALE_LOCK.lock().unwrap();
        set_web_locale(Some("en"));
        // 有 key 的文案：作用域外会被翻成英文。
        assert_eq!(tr_own("搜索"), "Search");
        // 作用域内原样返回。
        let inside = without_translation(|| tr_own("搜索"));
        assert_eq!(inside, "搜索");
        assert_eq!(without_translation(|| tr_text("大小未知")), "大小未知");
        // 出来以后恢复翻译。
        assert_eq!(tr_own("搜索"), "Search");
        set_web_locale(None);
    }

    #[test]
    fn tr_text_translates_template_before_format() {
        let _guard = LOCALE_LOCK.lock().unwrap();
        set_web_locale(Some("en"));
        let rendered = tr_text("{active} 个下载中").replace("{active}", "12");
        assert_eq!(rendered, "12 downloading");
        set_web_locale(None);
    }

    /// 语言包 / `assets/locales` 都没有的自有文案走 own-en.json；中文语言包下保持原文。
    /// 模板串必须先取译文再填参：`tr_fmt` 的顺序 `{}` 与 `tr_named` 的具名占位符。
    #[test]
    fn template_helpers_translate_before_filling() {
        let _guard = LOCALE_LOCK.lock().unwrap();
        set_web_locale(Some("en"));
        assert_eq!(tr_fmt("{} 次请求", &["12".to_string()]), "12 requests");
        assert_eq!(
            tr_named("删除社区失败：{message}", &[("message", "boom")]),
            "Failed to delete the community: boom"
        );
        set_web_locale(None);
    }

    /// 分片覆盖生成表：生成表把「公开群组」反查成 SavedOpenGroup（英文 OPEN GROUP），
    /// 设置页群组类型必须用分片里的自有英文。
    #[test]
    fn has_translation_recognizes_labels_but_not_user_data() {
        let _guard = LOCALE_LOCK.lock().unwrap();
        set_web_locale(Some("en"));
        assert!(has_translation("公开群组"));
        assert!(!has_translation("产品需求群"));
        set_web_locale(None);
    }

    #[test]
    fn shard_overrides_generated_reverse_lookup() {
        let _guard = LOCALE_LOCK.lock().unwrap();
        set_web_locale(Some("en"));
        assert_eq!(tr_own("公开群组"), "Public group");
        set_web_locale(None);
    }

    #[test]
    fn shard_own_entries_are_visible_without_locale() {
        let _guard = LOCALE_LOCK.lock().unwrap();
        set_web_locale(None);
        assert!(has_non_tdlib_text("已填写（仅本次会话有效）"));
        assert!(has_non_tdlib_text("客户端未就绪，丢弃 {name}"));
        set_web_locale(Some("zh-CN"));
        assert!(has_non_tdlib_text("已填写（仅本次会话有效）"));
        set_web_locale(None);
    }

    #[test]
    fn own_table_covers_unigram_missing_strings() {
        let _guard = LOCALE_LOCK.lock().unwrap();
        set_web_locale(Some("en"));
        assert_eq!(tr_text("本地文件不存在"), "The local file no longer exists");
        set_web_locale(Some("zh-CN"));
        assert_eq!(tr_text("本地文件不存在"), "本地文件不存在");
        set_web_locale(None);
    }

    #[test]
    fn own_secret_chat_intro_localizes_by_locale() {
        let _guard = LOCALE_LOCK.lock().unwrap();
        const E2E: &str = "此对话已端到端加密，只有您和对方可以阅读。";
        const LOCAL: &str = "消息仅保存在您和对方的设备上，不经过云端。";
        const MANAGE: &str = "在资料页可以查看加密密钥，并设置阅后即焚计时器。";
        // 三个 key 都必须登记在 OWN_EN 里，否则切英文会原样露出中文。
        for key in [
            "own.secret_chat.e2e",
            "own.secret_chat.local",
            "own.secret_chat.manage",
        ] {
            assert!(
                OWN_EN
                    .iter()
                    .any(|(candidate, text)| *candidate == key && !text.is_empty()),
                "OWN_EN 缺少自有 key: {key}"
            );
        }
        // 中文语言包：原样返回调用方文案。
        set_web_locale(Some("zh-CN"));
        assert_eq!(tr_own(E2E), E2E);
        assert_eq!(tr_own(LOCAL), LOCAL);
        assert_eq!(tr_own(MANAGE), MANAGE);
        // 英文 / 语言包还没加载（None）：直白英文译文。
        for locale in [Some("en"), None] {
            set_web_locale(locale);
            assert_eq!(
                tr_own(E2E),
                "This chat is end-to-end encrypted. Only you and the other person can read its messages."
            );
            assert_eq!(
                tr_own(LOCAL),
                "Messages are stored only on your and their devices, not in the cloud."
            );
            assert_eq!(
                tr_own(MANAGE),
                "You can view the encryption key and set a self-destruct timer in the profile."
            );
        }
        set_web_locale(None);
    }

    /// 下载管理器「该文件已被删除」：自有 key 在中文语言包下保持原文，
    /// 其它语言走 OWN_EN，两边都不能出现「切了语言还是中文」或空串。
    #[test]
    fn own_downloads_file_deleted_localizes_by_locale() {
        let _guard = LOCALE_LOCK.lock().unwrap();
        const MISSING: &str = "该文件已被删除";
        // 没登记 OWN_EN 的话切英文会原样露出中文。
        assert!(
            OWN_EN
                .iter()
                .any(|(key, text)| *key == "own.downloads.file_deleted" && !text.is_empty()),
            "OWN_EN 缺少自有 key: own.downloads.file_deleted"
        );
        set_web_locale(Some("zh-CN"));
        assert_eq!(tr_own(MISSING), MISSING);
        for locale in [Some("en"), None] {
            set_web_locale(locale);
            assert_eq!(tr_own(MISSING), "This file was deleted");
        }
        set_web_locale(None);
    }

    #[test]
    fn parses_tdlib_language_pack_strings() {
        let json = serde_json::json!([
            {"key":"Language","value":{"@type":"languagePackStringValueOrdinary","value":"语言"}},
            {"key":"Days","value":{"@type":"languagePackStringValuePluralized","zero_value":"","one_value":"{n} 天","other_value":"{n} 天"}},
            {"key":"Deleted","value":{"@type":"languagePackStringValueDeleted"}}
        ]);
        let flat = parse_tdlib_strings(json.as_array().unwrap());
        assert_eq!(flat.get("Language").map(String::as_str), Some("语言"));
        assert_eq!(flat.get("Days").map(String::as_str), Some("{n} 天"));
        assert!(!flat.contains_key("Deleted"));
    }

    #[test]
    fn language_pack_roundtrip_and_percent() {
        let dir = std::env::temp_dir().join(format!("td-egui-i18n-{}", std::process::id()));
        let mut strings = HashMap::new();
        strings.insert("Language".to_owned(), "Idioma".to_owned());
        save_pack(&dir, "es", &strings).unwrap();
        assert_eq!(
            load_pack(&dir, "es").and_then(|pack| pack.get("Language").cloned()),
            Some("Idioma".to_owned())
        );
        let info = packs_from_tdlib(
            &[serde_json::json!({
                "id":"es",
                "name":"Spanish",
                "native_name":"Español",
                "total_string_count":10,
                "translated_string_count":9
            })],
            &dir,
        );
        assert_eq!(info[0].percent(), 90);
        assert!(info[0].is_installed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn web_locale_alignment_switches_own_strings() {
        let _guard = LOCALE_LOCK.lock().unwrap();
        set_web_locale(Some("en"));
        assert_eq!(tr_own("已缓存"), "Cached");
        assert_eq!(tr_own("设置"), "Settings");
        set_web_locale(Some("zh-CN"));
        assert_eq!(tr_own("已缓存"), "已缓存");
        set_web_locale(Some("ru"));
        assert_eq!(tr_own("已缓存"), "В кэше");
        set_web_locale(None);
    }

    #[test]
    fn web_key_lookup_uses_current_locale() {
        let _guard = LOCALE_LOCK.lock().unwrap();
        set_web_locale(Some("en"));
        assert_eq!(web("language.cached", "已缓存"), "Cached");
        assert_eq!(web("missing.key", "自有文案"), "自有文案");
        set_web_locale(None);
    }

    #[test]
    fn web_pack_ids_map_to_web_locales() {
        assert_eq!(web_locale_for_pack("zh-hans"), Some("zh-CN"));
        assert_eq!(web_locale_for_pack("zh-hant"), Some("zh-TW"));
        assert_eq!(web_locale_for_pack("en"), Some("en"));
        assert_eq!(web_locale_for_pack("ja"), None);
    }

    #[test]
    fn presence_and_common_keys_exist_in_bundled_english() {
        // 状态行 / 连接态 / 通用标签改走 key（models.rs、app.rs）：
        // key 写错或打包表缺了会在切英文时静默回退中文，所以这里逐个断言存在。
        let keys = [
            "Online",
            "Lately",
            "WithinAWeek",
            "WithinAMonth",
            "ALongTimeAgo",
            "LastSeenNow",
            "LastSeenMinutes",
            "LastSeenHours",
            "Typing",
            "WaitingForNetwork",
            "Connecting",
            "Updating",
            "Connected",
            "StartMessaging",
            "FilterArchived",
            "ArchivedChats",
            "Contacts",
            "Settings",
            "AttachAudio",
            "FilterGroups",
            "FilterChannels",
            "Bot",
            "SavedMessages",
            "SecretChat",
        ];
        for key in keys {
            assert!(bundled_en().contains_key(key), "缺少官方语言包 key: {key}");
        }
        assert_eq!(
            bundled_en().get("Online").map(String::as_str),
            Some("online")
        );
        assert_eq!(
            bundled_en().get("Lately").map(String::as_str),
            Some("last seen recently")
        );
    }
    #[test]
    fn privacy_and_folder_keys_exist_in_bundled_english() {
        // 这些 key 直接写进了设置页（隐私 / 文件夹）：必须真的存在于打包的 英文表
        // 否则切到英文时会静默回退中文。
        let keys = [
            "PrivacyPhone",
            "PrivacyPhoneTitle",
            "PrivacyLastSeen",
            "LastSeenTitle",
            "PrivacyProfilePhoto",
            "PrivacyProfilePhotoTitle",
            "PrivacyBio",
            "PrivacyBioTitle",
            "PrivacyBirthday",
            "PrivacyBirthdayTitle",
            "PrivacyMusic",
            "PrivacyMusicTitle",
            "PrivacyForwards",
            "PrivacyForwardsTitle",
            "PrivacyVoiceMessages",
            "PrivacyVoiceMessagesTitle",
            "PrivacyMessages",
            "PrivacyMessagesTitle",
            "WhoCanAddMe",
            "LastSeenEverybody",
            "LastSeenContacts",
            "LastSeenNobody",
            "Filters",
            "CreateNewFilterInfo",
            // 隐私项弹窗：例外块文案与说明（settings_security/privacy.rs 直接引用）
            "AddExceptions",
            "CustomShareSettingsHelp",
            "AlwaysAllow",
            "NeverAllow",
            "AlwaysShareWith",
            "NeverShareWith",
            "PrivacyPhoneInfo2",
            "PrivacyPhoneTitle2",
            "PrivacyProfilePhotoInfo2",
            "PrivacyBioInfo3",
            "PrivacyBirthdayInfo3",
            "PrivacyMusicInfo3",
            "PrivacyForwardsInfo2",
            "CustomCallInfo",
            "CustomShareGiftsInfo",
            "PrivacyVoiceMessagesInfo2",
            "CustomShareInfo",
            "PrivateMessagesExceptions",
            "PrivateMessagesExceptionsHeader",
            "PrivateMessagesExceptionsInfo",
            "PrivateMessagesChargePrice",
            "HideReadTime",
        ];
        for key in keys {
            assert!(bundled_en().contains_key(key), "缺少官方语言包 key: {key}");
        }
        assert_eq!(
            bundled_en().get("PrivacyMessagesTitle").map(String::as_str),
            Some("Who can send me messages?")
        );
    }
    #[test]
    fn privacy_titles_resolve_to_english_with_en_pack() {
        let _guard = LOCALE_LOCK.lock().unwrap();
        // 用打包的 en 语言包（与 <data_dir>/langpack/en.json 同源）当「当前语言包」，
        // 验证设置页隐私项会真的变成英文，而不是回退中文。
        let mut i18n = I18n::new();
        i18n.set_pack_strings(bundled_en().clone());
        assert_eq!(
            i18n.tr("PrivacyMessagesTitle", "谁可以给我发消息"),
            "Who can send me messages?"
        );
        assert_eq!(
            i18n.tr("LastSeenTitle", "谁可以看到我的最后上线时间"),
            "Who can see my last seen time?"
        );
        assert_eq!(
            i18n.tr("WhoCanAddMe", "谁可以邀请我加入群组和频道"),
            "Who can add me?"
        );
        assert_eq!(i18n.tr("LastSeenEverybody", "所有人"), "Everybody");
        assert_eq!(i18n.tr("Filters", "我的文件夹"), "Chat Folders");
        // 没有语言包 key 的（通话 / 礼物标题）必须回退中文，不能变空。
        assert_eq!(
            i18n.tr("PrivacyCallsTitle", "谁可以给我打电话"),
            "谁可以给我打电话"
        );
        i18n.set_pack_strings(HashMap::new());
    }
    /// 手写分片的每个语言包 key 都必须真的存在于打包英文语言包里：禁止按中文猜 key。
    #[test]
    fn extra_key_shards_reference_real_unigram_keys() {
        let mut seen: HashMap<String, String> = HashMap::new();
        for (area, json) in key_shards() {
            let map: HashMap<String, String> = serde_json::from_str(json)
                .unwrap_or_else(|error| panic!("{area}: JSON 解析失败: {error}"));
            for (source, target) in &map {
                if let Some(english) = target.strip_prefix("own:") {
                    assert!(!source.trim().is_empty(), "{area}: 空中文原文");
                    assert!(
                        !english.trim().is_empty(),
                        "{area}: {source} 的 own 英文为空"
                    );
                    continue;
                }
                assert!(
                    bundled_en()
                        .get(target)
                        .is_some_and(|text| !text.is_empty()),
                    "{area}: {source} → {target} 不在官方英文语言包里（禁止按中文猜 key）"
                );
                if let Some(previous) = seen.insert(source.clone(), target.clone()) {
                    assert_eq!(
                        previous, *target,
                        "{area}: {source} 在别的分片里映射到了 {previous}"
                    );
                }
            }
        }
    }

    #[test]
    fn builtin_packs_fall_back_when_no_files() {
        let packs = builtin_packs(&std::env::temp_dir().join("td-egui-i18n-missing"));
        assert_eq!(packs.len(), crate::settings::LANGUAGES.len());
        let ids: Vec<&str> = packs.iter().map(|pack| pack.id.as_str()).collect();
        assert_eq!(
            ids,
            ["de", "en", "es", "fr", "ru", "ja", "zh-hans", "zh-hant"]
        );
    }

    /// 已缓存的语言包排最前面，其余按本地名；下载完成后重新排序会把它提到顶部。
    #[test]
    fn sort_packs_puts_installed_first() {
        let mut packs = vec![
            LangPackInfo {
                id: "zh-hans".to_owned(),
                native_name: "简体中文".to_owned(),
                is_installed: true,
                ..LangPackInfo::default()
            },
            LangPackInfo {
                id: "de".to_owned(),
                native_name: "Deutsch".to_owned(),
                ..LangPackInfo::default()
            },
            LangPackInfo {
                id: "en".to_owned(),
                native_name: "English".to_owned(),
                is_installed: true,
                ..LangPackInfo::default()
            },
            LangPackInfo {
                id: "es".to_owned(),
                native_name: "Español".to_owned(),
                ..LangPackInfo::default()
            },
        ];
        sort_packs(&mut packs);
        let ids: Vec<&str> = packs.iter().map(|pack| pack.id.as_str()).collect();
        // 已安装：en、zh-hans（按本地名排序）；未安装：de、es（按本地名排序）。
        assert_eq!(ids, ["en", "zh-hans", "de", "es"]);
        if let Some(pack) = packs.iter_mut().find(|pack| pack.id == "es") {
            pack.is_installed = true;
        }
        sort_packs(&mut packs);
        let ids: Vec<&str> = packs.iter().map(|pack| pack.id.as_str()).collect();
        assert_eq!(ids, ["en", "es", "zh-hans", "de"]);
    }

    /// JSON 夹具直接走唯一实现：ordinary 取原文、pluralized 取第一个存在的复数形式、deleted 跳过。
    #[test]
    fn language_pack_strings_flatten_from_json() {
        let json = serde_json::json!([
            {"@type":"languagePackString","key":"Language","value":{"@type":"languagePackStringValueOrdinary","value":"语言"}},
            {
                "@type":"languagePackString",
                "key":"Days",
                "value":{
                    "@type":"languagePackStringValuePluralized",
                    "zero_value":"",
                    "one_value":"{n} 天",
                    "two_value":"{n} 天",
                    "few_value":"{n} 天",
                    "many_value":"{n} 天",
                    "other_value":"{n} 天"
                }
            },
            {"@type":"languagePackString","key":"Deleted","value":{"@type":"languagePackStringValueDeleted"}}
        ]);
        let flat = parse_tdlib_strings(json.as_array().unwrap());
        assert_eq!(flat.get("Language").map(String::as_str), Some("语言"));
        assert_eq!(flat.get("Days").map(String::as_str), Some("{n} 天"));
        assert!(!flat.contains_key("Deleted"));
    }

    #[test]
    fn language_pack_infos_from_json() {
        let dir = std::env::temp_dir().join(format!("td-egui-i18n-json-{}", std::process::id()));
        let json = serde_json::json!([{
            "@type":"languagePackInfo",
            "id":"es",
            "base_language_pack_id":"",
            "name":"Spanish",
            "native_name":"Español",
            "plural_code":"es",
            "is_official":true,
            "is_rtl":false,
            "is_beta":false,
            "is_installed":false,
            "total_string_count":10,
            "translated_string_count":9,
            "local_string_count":0,
            "translation_url":""
        }]);
        let packs = packs_from_tdlib(json.as_array().unwrap(), &dir);
        assert_eq!(packs.len(), 1);
        assert_eq!(packs[0].id, "es");
        assert_eq!(packs[0].percent(), 90);
        assert!(!packs[0].is_installed);
    }
}
