//! 本地配置持久化。
//!
//! 端把设置写进 localStorage：启动时 JSON.parse 后与默认值
//! 深合并，watch(settings, …, { deep: true }) 每次改动同步落盘，JSON 坏了就删掉回退默认。
//! 原生客户端没有 WebView / localStorage，这里落到本机 JSON 文件：
//!
//! - 路径：<数据目录>/settings.json（与 TDLib 数据同目录；默认便携：release 为 exe 同级
//!   data/，debug 为仓库 run-data/；示例数据构建单独用 data-demo/ / run-data-demo/）。
//!   自定义位置由 exe 同级 tdeeeg-data-location.txt 引导）
//! - 结构：{ schema_version, app, app_version, saved_at_unix, settings }
//! - 兼容：#[serde(default)] 等价于 mergeSettings——缺字段回落默认、未知字段忽略
//! - 写入：先写 settings.json.tmp 再 rename（原子替换，断电不会留半截文件）
//! - 时机：改动后约 1 秒防抖自动保存 + 退出时兜底（每次改动同步写）
//!
//! 开发者选项页提供「导出配置文件 / 导入配置文件」，格式与本地文件完全一致，
//! 用于备份和换机迁移。API Key、两步验证密码等敏感项带 #[serde(skip)]，不写入文件。

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::paint::Rgb;

use super::account_scope::LegacyAccountAppearance;
use super::{
    account::AccountExtra, AccountSettings, EmojiPreferences, ProfileSettings, Settings, Wallpaper,
    ACCOUNT_SETTINGS_REVISION,
};

/// 配置文件格式版本。新增字段靠 #[serde(default)] 兼容；破坏性改动才 +1 并写迁移。
///
/// v3：账号设置（资料 / 通知 / 隐私 / 存储 / 翻译 / 钱包 / AI 托管与工具等）按账户写
/// <账户目录>/account.json；外观（主题 / 壁纸 / 气泡 / emoji 偏好）与 AI 供应商回到
/// 全局 settings.json。旧 v1 / v2 文件在启动时迁移。
pub const SCHEMA_VERSION: u32 = 3;
/// 文件里的应用标识（导入时用来拒绝其它程序导出的 JSON）。
/// 数据目录 / 配置标识的兼容值；保留用于读取已有用户数据。
pub const APP_NAME: &str = "tdeeeg";
/// 配置文件名（放在 TDLib 数据目录里）。
const FILE_NAME: &str = "settings.json";
/// 单次读入的上限：误选成几 GB 的文件时直接报错，不要先把内存打满。
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// 自动保存：多久检查一次设置有没有变。
const CHECK_INTERVAL: Duration = Duration::from_millis(700);
/// 连续改动时，最后一次改动后静置多久才落盘（防抖）。
const DEBOUNCE: Duration = Duration::from_millis(900);
/// 写盘失败后的重试间隔（避免每 700ms 刷一次日志）。
const RETRY_INTERVAL: Duration = Duration::from_secs(5);

// ── 文件格式 ────────────────────────────────────────────────────

/// 落盘 / 导出的配置文档。settings 就是内存里的 Settings，一一对应。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ConfigFile {
    /// 格式版本
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// 应用标识（tdeeeg）
    #[serde(default)]
    pub app: String,
    /// 写入这份文件的应用版本
    #[serde(default)]
    pub app_version: String,
    /// 写入时间（Unix 秒；纯机器可读，界面不显示）
    #[serde(default)]
    pub saved_at_unix: u64,
    /// 全部设置
    #[serde(default)]
    pub settings: Settings,
}

fn default_schema_version() -> u32 {
    // 缺字段 = 旧文件：按 v1 处理，才能把资料等账户字段分发给账户。
    // 新写入的文件由 document_json 显式写 SCHEMA_VERSION。
    1
}

/// 载入结果：note 非空表示配置文件缺失以外的异常（损坏 / 版本过新），界面可提示。
pub struct LoadOutcome {
    pub settings: Settings,
    pub note: Option<String>,
    /// 文件里读到 / 推断出的格式版本；低于当前版本时调用方负责迁移账户级设置。
    pub schema_version: u32,
}

// ── 路径 ────────────────────────────────────────────────────────

/// 本地配置文件路径（与 TDLib 数据同目录，默认便携，支持自定义位置）。
pub fn config_path() -> PathBuf {
    crate::tdlib::default_data_dir().join(FILE_NAME)
}

// ── 载入 / 保存 / 导入 / 导出 ───────────────────────────────────

/// 启动时读取本地配置；文件不存在返回默认值，损坏则备份后回退默认值。
pub fn load() -> LoadOutcome {
    load_file(&config_path())
}

fn load_file(path: &Path) -> LoadOutcome {
    let mut out = LoadOutcome {
        settings: Settings::default(),
        note: None,
        schema_version: SCHEMA_VERSION,
    };
    if let Ok(mut slot) = LOAD_NOTE.lock() {
        *slot = None;
    }
    match std::fs::read_to_string(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            out.note = Some(crate::i18n::tr_named(
                "own.settings.failed_to_read_the_config_file_e_using_default_settings",
                &[("e", &e.to_string())],
            ))
        }
        Ok(raw) => match parse_document_with_version(&raw) {
            Ok((settings, version)) => {
                out.settings = settings;
                out.schema_version = version;
            }
            Err(e) => {
                let backup = backup_corrupt(path);
                out.note = Some(match backup {
                    Some(p) => crate::i18n::tr_fmt(
                        "own.appdata.the_settings_file_is_corrupted_e_backed_up_to_and_reverted_to_de",
                        &[e.to_string(), p.display().to_string()],
                    ),
                    None => crate::i18n::tr_named(
                        "own.appdata.the_settings_file_is_corrupted_e_reverted_to_defaults",
                        &[("e", &e.to_string())],
                    ),
                });
            }
        },
    }
    if let Some(note) = &out.note {
        eprintln!("[settings] {note}");
        set_load_note(note.clone());
    }
    out
}

/// 保存到默认路径（自动保存 / 退出兜底）。
pub fn save(settings: &Settings) -> Result<PathBuf, String> {
    let path = config_path();
    save_to(settings, &path)?;
    Ok(path)
}

/// 保存到指定路径（带临时文件 + rename 的原子替换）。
fn save_to(settings: &Settings, path: &Path) -> Result<(), String> {
    let json = global_document_json(settings)?;
    write_atomic(path, &json)?;
    record_saved();
    Ok(())
}

/// 导出到用户选择的位置（开发者选项「导出配置文件」）。
///
/// 直接写目标文件（跨磁盘时 rename 不可用）。
pub fn export_to(settings: &Settings, path: &Path) -> Result<(), String> {
    let json = document_json(settings)?;
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir).map_err(|e| format!("创建目录失败：{e}"))?;
        }
    }
    std::fs::write(path, json).map_err(|e| format!("写入 {} 失败：{e}", path.display()))
}

/// 从用户选择的文件导入设置（开发者选项「导入配置文件」）。
///
/// 只解析、不改内存；调用方拿到 Settings 后整体替换并让页面标脏。
pub fn import_from(path: &Path) -> Result<Settings, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!(
            "文件过大（{} KB），配置文件不应超过 {} KB",
            meta.len() / 1024,
            MAX_FILE_BYTES / 1024
        ));
    }
    let raw =
        std::fs::read_to_string(path).map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
    parse_document(&raw)
}

/// 解析配置文档（本地文件和导入文件共用）。
///
/// 兼容两种写法：
/// - 标准文档：{ schema_version, app, settings: {…} }
/// - 顶层裸 Settings / 手写：没有 settings 包装，但有 theme 等键
pub fn parse_document(raw: &str) -> Result<Settings, String> {
    parse_document_with_version(raw).map(|(settings, _)| settings)
}

/// 解析并同时返回文件格式版本（迁移账户级设置时用）。
pub fn parse_document_with_version(raw: &str) -> Result<(Settings, u32), String> {
    let value: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("JSON 解析失败：{e}"))?;
    let obj = value
        .as_object()
        .ok_or_else(|| "配置文件必须是 JSON 对象".to_owned())?;

    if obj.contains_key("settings") {
        let has_dark = value
            .get("settings")
            .and_then(serde_json::Value::as_object)
            .is_some_and(|settings| settings.contains_key("wallpaper_dark"));
        let mut cfg: ConfigFile =
            serde_json::from_value(value).map_err(|e| format!("配置字段格式不正确：{e}"))?;
        if !cfg.app.is_empty() && cfg.app != APP_NAME {
            return Err(format!("这不是 tdeeeg 的配置文件（app = {}）", cfg.app));
        }
        let version = cfg.schema_version.max(1);
        if version > SCHEMA_VERSION {
            return Err(format!(
                "配置文件版本过新（v{version}），当前版本只支持到 v{SCHEMA_VERSION}"
            ));
        }
        if !has_dark {
            cfg.settings.wallpaper_dark = Wallpaper::Default;
            cfg.settings.wallpaper_dark_image = None;
            cfg.settings.wallpaper_dark_video = None;
        }
        return Ok((cfg.settings, version));
    }

    // 没有 wrapper：只接受看起来像设置的 JSON，避免随手选个 JSON 就把配置清空
    if obj.contains_key("theme") || obj.contains_key("accent") || obj.contains_key("wallpaper") {
        let has_dark = obj.contains_key("wallpaper_dark");
        let mut settings: Settings =
            serde_json::from_value(value).map_err(|e| format!("配置字段格式不正确：{e}"))?;
        if !has_dark {
            settings.wallpaper_dark = Wallpaper::Default;
            settings.wallpaper_dark_image = None;
            settings.wallpaper_dark_video = None;
        }
        return Ok((settings, 1));
    }

    Err("不是 tdeeeg 配置文件（缺少 settings 字段）".to_owned())
}

/// 落盘 / 导出文档的借用视图：字段名与顺序和 [`ConfigFile`] 一致，
/// 序列化结果逐字节相同，只是 `settings` 改成借用。
///
/// H11：写盘 / 导出不再为了序列化整份复制一份 `Settings`。
#[derive(serde::Serialize)]
struct ConfigFileRef<'a> {
    schema_version: u32,
    app: &'static str,
    app_version: &'static str,
    saved_at_unix: u64,
    settings: &'a Settings,
}

/// 把设置序列化成标准配置文档（本地保存和导出共用）。
pub fn document_json(settings: &Settings) -> Result<String, String> {
    let doc = ConfigFileRef {
        schema_version: SCHEMA_VERSION,
        app: APP_NAME,
        app_version: env!("CARGO_PKG_VERSION"),
        saved_at_unix: unix_now(),
        settings,
    };
    serde_json::to_string_pretty(&doc).map_err(|e| format!("配置序列化失败：{e}"))
}

/// 设置内容的指纹（只比较设置本身，不含写入时间），自动保存用它判断有没有改动。
fn fingerprint(settings: &Settings) -> String {
    serde_json::to_string(&without_account_scope(settings)).unwrap_or_default()
}

/// 全局文件只保存应用级偏好：账户级字段先清回默认值，避免写入某个账户的资料 / 偏好。
///
/// H11 例外（保留 clone 的理由）：调用方拿到结果后要继续序列化，而这些账户级
/// key 在输出里必须仍然存在、且保持 `Settings` 的字段顺序——用
/// `serde(skip_serializing_if)` 会让 key 消失，先 `to_value` 再删 key 会把整份
/// 文档变成 serde_json `Value` 的字母序，两者都会改掉 settings.json 的既有格式
/// （指纹字符串也随之变化）。serde 没有「借一份、只换其中几个字段」的写法，
/// 手写全字段 Serialize 又会在新增设置项时静默漏写全局文件，所以只能复制一份
/// 再复位。
fn without_account_scope(settings: &Settings) -> Settings {
    // H11：写盘前把账户级字段清回默认值，只能在副本上复位（理由见上）。
    let mut global = settings.clone();
    AccountSettings::reset(&mut global);
    global
}

/// 全局 settings.json 的内容（账户级字段已清空）；导出走 document_json（含当前账户）。
pub fn global_document_json(settings: &Settings) -> Result<String, String> {
    document_json(&without_account_scope(settings))
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn write_atomic(path: &Path, contents: &str) -> Result<(), String> {
    use std::io::Write;

    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir).map_err(|e| format!("创建目录失败：{e}"))?;
        }
    }
    let tmp = path.with_extension("json.tmp");
    {
        let mut file =
            std::fs::File::create(&tmp).map_err(|e| format!("写入 {} 失败：{e}", tmp.display()))?;
        file.write_all(contents.as_bytes())
            .map_err(|e| format!("写入 {} 失败：{e}", tmp.display()))?;
        let _ = file.sync_all();
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("替换 {} 失败：{e}", path.display())
    })
}

/// 损坏文件先改名备份，避免下一次自动保存把它直接覆盖掉。
fn backup_corrupt(path: &Path) -> Option<PathBuf> {
    let backup = path.with_extension("json.bak");
    let _ = std::fs::remove_file(&backup);
    std::fs::rename(path, &backup).ok().map(|_| backup)
}

/// 在系统文件管理器里定位配置文件（开发者选项「打开所在文件夹」）。
pub fn reveal(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let spawned = std::process::Command::new("explorer")
        .arg("/select,")
        .arg(path)
        .spawn();
    #[cfg(target_os = "macos")]
    let spawned = std::process::Command::new("open")
        .arg("-R")
        .arg(path)
        .spawn();
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    let spawned = std::process::Command::new("xdg-open")
        .arg(path.parent().unwrap_or(path))
        .spawn();

    spawned
        .map(|_| ())
        .map_err(|e| format!("无法打开文件管理器：{e}"))
}

// ── 运行状态（给开发者页展示）───────────────────────────────────

static LAST_SAVED: Mutex<Option<Instant>> = Mutex::new(None);
static LAST_ERROR: Mutex<Option<String>> = Mutex::new(None);
static LOAD_NOTE: Mutex<Option<String>> = Mutex::new(None);

fn record_saved() {
    if let Ok(mut slot) = LAST_SAVED.lock() {
        *slot = Some(Instant::now());
    }
    if let Ok(mut slot) = LAST_ERROR.lock() {
        *slot = None;
    }
}

fn set_last_error(error: String) {
    if let Ok(mut slot) = LAST_ERROR.lock() {
        *slot = Some(error);
    }
}

fn set_load_note(note: String) {
    if let Ok(mut slot) = LOAD_NOTE.lock() {
        *slot = Some(note);
    }
}

/// 开发者页展示用的持久化状态快照。
#[derive(Debug, Clone)]
pub struct PersistStatus {
    pub path: PathBuf,
    pub exists: bool,
    pub size: u64,
    /// 最近一次成功写盘时间（本次会话内）
    pub last_saved: Option<Instant>,
    /// 最近一次写盘失败原因（成功后清空）
    pub last_error: Option<String>,
    /// 启动时配置文件损坏 / 版本过新的提示
    pub load_note: Option<String>,
    /// 本次会话被调试环境变量接管，不写盘（避免截图用的主题覆盖污染真实配置）
    pub readonly: bool,
}

/// 账户级设置文件路径（"<账户目录>/account.json"）。
pub fn account_config_path(account_dir: &Path) -> PathBuf {
    account_dir.join(super::ACCOUNT_SETTINGS_FILE)
}

/// v1 / v2 account.json 的字段形状：profile / emoji / 壁纸 / account_extra / revision。
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(default)]
pub struct LegacyAccountFile {
    pub profile: ProfileSettings,
    pub emoji: EmojiPreferences,
    pub wallpaper: Wallpaper,
    pub wallpaper_image: Option<PathBuf>,
    pub wallpaper_video: Option<PathBuf>,
    pub wallpaper_fullscreen: bool,
    pub wallpaper_overlay: u8,
    pub account_extra: AccountExtra,
    pub revision: u8,
}

/// 启动迁移：把 v1 / v2 的全局 settings.json 与 account.json 迁到当前作用域划分。
///
/// 规则见 `AccountSettings` 顶部说明；只处理 `loaded.schema_version < SCHEMA_VERSION`
/// 的文件，可重复调用（已写新格式的账户文件按 revision 跳过）。
pub fn migrate_settings_scope(
    data_dir: &Path,
    accounts: &crate::accounts::AccountRegistry,
    loaded: &mut LoadOutcome,
) {
    if loaded.schema_version >= SCHEMA_VERSION {
        return;
    }
    let from = loaded.schema_version;
    let active_id = accounts.active_id().to_owned();
    let active_dir = crate::accounts::account_dir(data_dir, &active_id);
    // v2：外观（壁纸 / 遮罩 / emoji）按账户存在当前账户的 account.json 里；
    // 外观跟随应用，把它并回全局设置。v1 的全局文件里已有外观，直接沿用。
    if from >= 2 {
        if let Some(appearance) = legacy_account_appearance(&active_dir) {
            appearance.apply_to(&mut loaded.settings);
        }
    }
    loaded.settings.emoji.sanitize();
    let legacy_global = loaded.settings.clone();
    for account in accounts.records() {
        let dir = crate::accounts::account_dir(data_dir, &account.id);
        let already_new =
            account_settings_revision(&dir).is_some_and(|rev| rev >= ACCOUNT_SETTINGS_REVISION);
        if already_new {
            continue;
        }
        let existing = load_legacy_account_file(&dir);
        let mut scoped = AccountSettings::default();
        if let Some(legacy) = existing {
            scoped.profile = legacy.profile;
            scoped.account_extra = legacy.account_extra;
        } else if account.id == active_id || from < 2 {
            // v1 全局文件里的资料要分发给还没有 account.json 的账户。
            scoped.profile = legacy_global.profile.clone();
            scoped.account_extra = legacy_global.account_extra.clone();
        }
        if account.id == active_id {
            // 全局文件里生效的账号级偏好（通知 / 存储 / 翻译 / AI 工具与接管等）归当前账户，
            // 其它账户保持默认，避免把当前账户的接管名单 / 聊天 id 复制到别的账户。
            scoped.inherit_legacy_global_prefs(&legacy_global);
        }
        // 迁移写出的就是当前格式；不写 revision 会被当成旧文件、丢掉刚迁进来的账号字段。
        scoped.revision = ACCOUNT_SETTINGS_REVISION;
        if let Err(error) = save_account_settings(&dir, &scoped) {
            eprintln!("[settings] 迁移账户设置 {} 失败：{error}", account.id);
        }
    }
    AccountSettings::reset(&mut loaded.settings);
    if let Some(scoped) = load_account_settings(&active_dir) {
        scoped.apply_to(&mut loaded.settings);
    }
    if let Err(error) = save_to(&loaded.settings, &data_dir.join(FILE_NAME)) {
        eprintln!("[settings] 保存迁移后的全局配置失败：{error}");
    }
    loaded.schema_version = SCHEMA_VERSION;
}

impl Default for LegacyAccountFile {
    fn default() -> Self {
        Self {
            profile: ProfileSettings::default(),
            emoji: EmojiPreferences::default(),
            wallpaper: Wallpaper::Default,
            wallpaper_image: None,
            wallpaper_video: None,
            wallpaper_fullscreen: false,
            wallpaper_overlay: 68,
            account_extra: AccountExtra::default(),
            revision: 0,
        }
    }
}

impl LegacyAccountFile {
    /// v1 / v2 的 account.json 会把默认的全屏壁纸值也写进去，单看字段分不出用户是否
    /// 亲手开过；只迁移仍是默认形态的文件（默认壁纸、无自定义图片 / 视频、遮罩 68）。
    fn migrate_fullscreen_default(&mut self) {
        let legacy_default = self.wallpaper_fullscreen
            && self.wallpaper == Wallpaper::Default
            && self.wallpaper_image.is_none()
            && self.wallpaper_video.is_none()
            && self.wallpaper_overlay == 68;
        if legacy_default {
            self.wallpaper_fullscreen = false;
        }
    }
}

fn account_file_revision(path: &Path) -> Option<u8> {
    let raw = std::fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    Some(
        value
            .get("revision")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
            .min(u64::from(u8::MAX)) as u8,
    )
}

/// 账户文件当前格式版本；文件不存在 / 解析失败返回 None。
pub fn account_settings_revision(account_dir: &Path) -> Option<u8> {
    account_file_revision(&account_config_path(account_dir))
}

/// v1 / v2 account.json 里仍有效的资料 / 账户扩展字段（新格式字段留默认）。
pub fn load_legacy_account_file(account_dir: &Path) -> Option<LegacyAccountFile> {
    let path = account_config_path(account_dir);
    let raw = std::fs::read_to_string(&path).ok()?;
    match serde_json::from_str::<LegacyAccountFile>(&raw) {
        Ok(file) => Some(file),
        Err(error) => {
            eprintln!(
                "[settings] 旧版账户配置 {:?} 解析失败: {error}，按缺省值迁移",
                path
            );
            None
        }
    }
}

/// 读取 v1 / v2 account.json 中属于全局外观的字段（壁纸 / 壁纸遮罩 / emoji 偏好）。
///
/// 已经升级到当前 revision 的文件返回 None（外观已归全局，不需要再迁）。
pub fn legacy_account_appearance(account_dir: &Path) -> Option<LegacyAccountAppearance> {
    let path = account_config_path(account_dir);
    if account_file_revision(&path).is_some_and(|rev| rev >= ACCOUNT_SETTINGS_REVISION) {
        return None;
    }
    let mut file = load_legacy_account_file(account_dir)?;
    if file.revision < 1 {
        file.migrate_fullscreen_default();
    }
    file.emoji.sanitize();
    Some(LegacyAccountAppearance {
        wallpaper: file.wallpaper,
        wallpaper_image: file.wallpaper_image,
        wallpaper_video: file.wallpaper_video,
        wallpaper_fullscreen: file.wallpaper_fullscreen,
        wallpaper_overlay: file.wallpaper_overlay,
        emoji: file.emoji,
    })
}

/// 读取账户级设置；文件不存在返回 None（调用方用默认值，不回退全局文件）。
///
/// rev < 2 的文件按迁移路径读取：只保留 profile / account_extra 到账户作用域；
/// 壁纸 / emoji 由 [legacy_account_appearance] 在启动迁移时并入全局外观。
pub fn load_account_settings(account_dir: &Path) -> Option<AccountSettings> {
    let path = account_config_path(account_dir);
    let raw = std::fs::read_to_string(&path).ok()?;
    let revision = account_file_revision(&path).unwrap_or(0);
    if revision < ACCOUNT_SETTINGS_REVISION {
        let legacy = match serde_json::from_str::<LegacyAccountFile>(&raw) {
            Ok(legacy) => legacy,
            Err(error) => {
                eprintln!(
                    "[settings] 账户配置 {:?} 解析失败: {error}，已备份并回退默认值",
                    path
                );
                backup_corrupt(&path);
                return None;
            }
        };
        let mut settings = AccountSettings::default();
        settings.profile = legacy.profile;
        settings.account_extra = legacy.account_extra;
        settings.revision = ACCOUNT_SETTINGS_REVISION;
        return Some(settings);
    }
    match serde_json::from_str::<AccountSettings>(&raw) {
        Ok(settings) => Some(settings),
        Err(error) => {
            eprintln!(
                "[settings] 账户配置 {:?} 解析失败: {error}，已备份并回退默认值",
                path
            );
            backup_corrupt(&path);
            None
        }
    }
}

/// 保存账户级设置（原子替换）。
pub fn save_account_settings(account_dir: &Path, settings: &AccountSettings) -> Result<(), String> {
    let json = serde_json::to_string_pretty(settings)
        .map_err(|error| format!("序列化账户配置失败：{error}"))?;
    write_atomic(&account_config_path(account_dir), &json)
}

/// 读取当前持久化状态。
pub fn status() -> PersistStatus {
    let path = config_path();
    let meta = std::fs::metadata(&path).ok();
    PersistStatus {
        exists: meta.is_some(),
        size: meta.map(|m| m.len()).unwrap_or(0),
        path,
        last_saved: LAST_SAVED.lock().ok().and_then(|slot| *slot),
        last_error: LAST_ERROR.lock().ok().and_then(|slot| slot.clone()),
        load_note: LOAD_NOTE.lock().ok().and_then(|slot| slot.clone()),
        readonly: debug_override_active(),
    }
}

/// 「上次保存」的短文案（相对时间，不引入时间库）。
pub fn last_saved_label(last_saved: Option<Instant>) -> String {
    let Some(saved) = last_saved else {
        return crate::i18n::tr_owned("own.legacy.not_saved_yet");
    };
    let secs = saved.elapsed().as_secs();
    match secs {
        0..=2 => crate::i18n::tr_owned("own.legacy.saved_just_now"),
        3..=59 => crate::i18n::tr_owned("own.legacy.saved_count_s_ago").replacen(
            "{count}",
            &secs.to_string(),
            1,
        ),
        60..=3599 => crate::i18n::tr_owned("own.legacy.saved_count_min_ago").replacen(
            "{count}",
            &(secs / 60).to_string(),
            1,
        ),
        _ => crate::i18n::tr_owned("own.legacy.saved_count_h_ago").replacen(
            "{count}",
            &(secs / 3600).to_string(),
            1,
        ),
    }
}

/// 截图 / 调试用主题环境变量会把设置改成「不是用户选的」值，这时不写盘。
pub fn debug_override_active() -> bool {
    ["TD_THEME", "TD_ACCENT", "TD_WALLPAPER", "TD_AVATAR_POS"]
        .iter()
        .any(|key| std::env::var_os(key).is_some())
}

// ── 防抖自动保存 ────────────────────────────────────────────────

/// 自动保存状态机：每帧调用 Autosave::tick，改动静置 0.9s 后原子写盘。
///
/// 同时维护两个文件：
/// - 全局 "<数据目录>/settings.json"：只含应用级偏好（外观 / 壁纸 / emoji、语言、代理、
///   高级 / 开发者选项、AI 供应商与联网搜索配置……）；
/// - 账户 "<账户目录>/account.json"：资料 / 通知 / 隐私 / 存储 / 翻译 / 钱包 /
///   AI 托管 / 工具开关 / MCP 服务器等账号级设置。
///
/// 用「序列化后指纹比较」判断改动，而不是让每个设置页手动标记脏——页面太多，
/// 漏标一次就会丢配置；这里 0.7s 序列化一次（几十 KB）开销可以忽略。
pub struct Autosave {
    /// 已落盘（或启动时载入）的全局设置指纹
    saved: String,
    /// 已落盘的账户级设置指纹
    saved_account: String,
    /// 等待落盘的最新指纹（全局, 账户级）
    pending: Option<(String, String)>,
    /// 最后一次检测时间
    checked_at: Option<Instant>,
    /// 本轮改动的起点（防抖计时）
    dirty_since: Option<Instant>,
    /// 上次写盘失败时间（重试退避）
    last_fail: Option<Instant>,
    /// 调试环境变量接管时禁用写盘
    disabled: bool,
    /// 当前账户设置文件（"<账户目录>/account.json"）；None = 不写账户级设置
    account_path: Option<PathBuf>,
}

impl Autosave {
    /// egui 兼容入口：只维护全局 settings.json。
    pub fn new(settings: &Settings) -> Self {
        Self::for_account(settings, None)
    }

    pub fn for_account(settings: &Settings, account_path: Option<PathBuf>) -> Self {
        Self {
            saved: fingerprint(settings),
            saved_account: AccountSettings::from_settings(settings).fingerprint(),
            pending: None,
            checked_at: None,
            dirty_since: None,
            last_fail: None,
            disabled: debug_override_active(),
            account_path,
        }
    }

    /// 切换账户后重置基线：新账户的设置不应被当成“待保存的改动”。
    pub fn retarget(&mut self, settings: &Settings, account_path: Option<PathBuf>) {
        self.saved = fingerprint(settings);
        self.saved_account = AccountSettings::from_settings(settings).fingerprint();
        self.pending = None;
        self.dirty_since = None;
        self.last_fail = None;
        self.account_path = account_path;
    }

    /// 本次会话是否禁用写盘（调试覆盖生效时）。
    pub fn disabled(&self) -> bool {
        self.disabled
    }

    fn save_now(&self, settings: &Settings) -> Result<(), String> {
        save(settings)?;
        if let Some(path) = &self.account_path {
            if let Some(dir) = path.parent() {
                save_account_settings(dir, &AccountSettings::from_settings(settings))?;
            }
        }
        Ok(())
    }

    /// 每帧调用：检测改动并在防抖结束后写盘。
    pub fn tick(&mut self, settings: &Settings) {
        if self.disabled {
            return;
        }
        let now = Instant::now();
        if let Some(checked) = self.checked_at {
            if now.duration_since(checked) < CHECK_INTERVAL {
                return;
            }
        }
        self.checked_at = Some(now);

        let current = fingerprint(settings);
        let current_account = AccountSettings::from_settings(settings).fingerprint();
        if current != self.saved || current_account != self.saved_account {
            if self.pending.is_none() {
                self.dirty_since = Some(now);
            }
            self.pending = Some((current, current_account));
        }

        let Some(pending) = self.pending.clone() else {
            return;
        };

        // 写盘失败后先等 5 秒再重试，避免每次检查都报错
        if self
            .last_fail
            .map(|at| now.duration_since(at) < RETRY_INTERVAL)
            .unwrap_or(false)
        {
            return;
        }

        let due = self
            .dirty_since
            .map(|at| now.duration_since(at) >= DEBOUNCE)
            .unwrap_or(true);
        if !due {
            return;
        }

        match self.save_now(settings) {
            Ok(_) => {
                self.saved = pending.0;
                self.saved_account = pending.1;
                self.pending = None;
                self.dirty_since = None;
                self.last_fail = None;
            }
            Err(e) => {
                eprintln!("[settings] 自动保存失败：{e}");
                set_last_error(e);
                self.last_fail = Some(now);
                self.dirty_since = Some(now);
            }
        }
    }

    /// 退出时兜底：还有没落盘的改动就同步写一次。
    pub fn flush(&mut self, settings: &Settings) {
        if self.disabled {
            return;
        }
        let current = fingerprint(settings);
        let current_account = AccountSettings::from_settings(settings).fingerprint();
        if current == self.saved && current_account == self.saved_account {
            return;
        }
        match self.save_now(settings) {
            Ok(_) => {
                self.saved = current;
                self.saved_account = current_account;
                self.pending = None;
                self.dirty_since = None;
            }
            Err(e) => eprintln!("[settings] 退出时保存失败：{e}"),
        }
    }
}

// ── 颜色（Rgb ↔ #rrggbb）────────────────────────────────────────

/// 供 serde(with = ...) 使用：Rgb 存成 #rrggbb 字符串，方便手改配置。
pub mod color {
    use crate::paint::Rgb;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(color: &Rgb, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&color.to_hex())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Rgb, D::Error> {
        let raw = String::deserialize(deserializer)?;
        crate::settings::persist::parse_hex_color(&raw).ok_or_else(|| {
            serde::de::Error::custom(format!("无效的颜色值 {}（应为 #rrggbb）", raw))
        })
    }
}

/// 供 serde(with = ...) 使用：Option<Rgb>，None 仍是 JSON null。
pub mod color_opt {
    use crate::paint::Rgb;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(color: &Option<Rgb>, serializer: S) -> Result<S::Ok, S::Error> {
        match color {
            Some(color) => serializer.serialize_some(&color.to_hex()),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Rgb>, D::Error> {
        let raw = Option::<String>::deserialize(deserializer)?;
        match raw {
            None => Ok(None),
            Some(raw) => crate::settings::persist::parse_hex_color(&raw)
                .map(Some)
                .ok_or_else(|| {
                    serde::de::Error::custom(format!("无效的颜色值 {}（应为 #rrggbb）", raw))
                }),
        }
    }
}

/// #rrggbb / rrggbb / #rgb / #rrggbbaa → Rgb（末尾 alpha 忽略）。
pub fn parse_hex_color(raw: &str) -> Option<Rgb> {
    Rgb::from_hex(raw)
}
