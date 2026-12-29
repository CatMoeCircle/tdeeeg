//! 多账户注册表。
//!
//! 账户 id 是从 0 开始递增的纯数字：每个账户的 TDLib /
//! 文件数据都在 "<data_dir>/accounts/<id>/" 下，例如
//! "<data_dir>/accounts/0/TDLib"、"<data_dir>/accounts/1/TDLib"；
//! 账户注册表在 "<data_dir>/accounts.json"。
//! 账户目录统一使用数字 id；加载时会把 "account-<时间戳>-<序号>" 目录原地迁移为数字。

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const LEGACY_ACCOUNT_ID: &str = "legacy";
const ACCOUNTS_DIR: &str = "accounts";
const FILE_NAME: &str = "accounts.json";
const SCHEMA_VERSION: u32 = 3;
pub const BUILTIN_API_LIMIT: usize = 5;

/// 账户头像在账户目录里的文件名（`accounts.json` 的 `avatar` 字段只记这个名字）。
///
/// 绝对路径由 [AccountRegistry::avatar_path] 现拼，换机器 / 换数据目录后仍然有效。
/// 头像只在账户**处于活动状态**时从 TDLib 落盘（file_id 属于各自的 client），
/// 所以它是「上次在这个客户端登录时」的副本。
pub const AVATAR_FILE_NAME: &str = "avatar.jpg";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AccountEntry {
    pub id: String,
    #[serde(default)]
    pub tg_id: Option<i64>,
    #[serde(default)]
    pub first_name: String,
    #[serde(default)]
    pub last_name: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub phone: String,
    #[serde(default)]
    pub accent: u8,
    #[serde(default)]
    pub logged_in: bool,
    #[serde(default)]
    pub avatar: Option<String>,
    #[serde(default)]
    pub use_test_dc: Option<bool>,
    #[serde(default)]
    pub custom_api: bool,
    #[serde(default)]
    pub api_id: Option<i64>,
    #[serde(default)]
    pub api_hash: Option<String>,
}

impl AccountEntry {
    pub fn pending(id: String) -> Self {
        Self {
            id,
            ..Self::default()
        }
    }

    /// 注册表里记录的 TDLib 参数是否与本次请求一致。
    ///
    /// `use_test_dc` 为 None 的旧记录按「不一致」处理：它的实际参数来自全局设置，
    /// 复用时必须写回显式值，否则注册表和 runtime 会各用一套参数。
    pub fn matches_tdlib_params(
        &self,
        use_test_dc: bool,
        api_id: Option<i64>,
        api_hash: Option<&str>,
    ) -> bool {
        let custom_api = api_id.is_some() || api_hash.is_some();
        self.use_test_dc == Some(use_test_dc)
            && self.custom_api == custom_api
            && self.api_id == api_id
            && self.api_hash.as_deref() == api_hash
    }

    pub fn display_name(&self) -> String {
        let name = format!("{} {}", self.first_name.trim(), self.last_name.trim())
            .trim()
            .to_owned();
        if name.is_empty() {
            "own.common.not_signed_in".to_owned()
        } else {
            name
        }
    }

    /// 账户切换页名称下方的一行说明。
    ///
    /// 有用户名显示 `@username`；**没有用户名时显示 Telegram 用户 ID**（`#<tg_id>`），
    /// 不再退回手机号——手机号可能被隐私设置隐藏，用户 ID 才是同一账号在不同设备上稳定的标识。
    /// ID 也没有时（注册表还没回写 getMe）才退回手机号 / 注册表序号；未登录账户显示「点击登录」。
    pub fn subtitle(&self) -> String {
        if !self.username.is_empty() {
            format!("@{}", self.username.trim_start_matches('@'))
        } else if let Some(tg_id) = self.tg_id {
            format!("ID: {tg_id}")
        } else if !self.phone.is_empty() {
            self.phone.clone()
        } else if self.logged_in {
            format!("ID: {}", self.id)
        } else {
            "own.common.tap_to_sign_in".to_owned()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AccountsFile {
    #[serde(default = "default_schema_version")]
    schema_version: u32,
    #[serde(default)]
    active_id: String,
    /// 下一个可用数字 id。删除账户后不复用旧编号。
    #[serde(default)]
    next_id: u64,
    #[serde(default)]
    accounts: Vec<AccountEntry>,
}

fn default_schema_version() -> u32 {
    SCHEMA_VERSION
}

impl Default for AccountsFile {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            active_id: String::new(),
            next_id: 0,
            accounts: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AccountRegistry {
    root: PathBuf,
    file: AccountsFile,
}

impl AccountRegistry {
    pub fn load(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let path = root.join(FILE_NAME);
        let existed = path.exists();
        let mut file = match std::fs::read_to_string(&path) {
            Ok(raw) => match serde_json::from_str::<AccountsFile>(&raw) {
                Ok(file) => file,
                Err(error) => {
                    eprintln!("[accounts] {path:?} 解析失败: {error}，已备份并回退默认注册表");
                    backup_corrupt(&path);
                    AccountsFile::default()
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => AccountsFile::default(),
            Err(error) => {
                eprintln!("[accounts] 读取 {path:?} 失败: {error}，本次使用默认注册表");
                AccountsFile::default()
            }
        };

        // 旧布局先迁移，再把旧 id 改成数字：v1 的 "legacy" 和 v2 的
        // "account-<时间戳>-<序号>" 在新规则里都不是合法 id。
        let mut changed = migrate_layout(&root, &mut file);
        if normalize_account_ids(&root, &mut file) {
            changed = true;
        }
        if file.schema_version != SCHEMA_VERSION {
            file.schema_version = SCHEMA_VERSION;
            changed = true;
        }

        let mut seen = std::collections::HashSet::new();
        let before = file.accounts.len();
        file.accounts
            .retain(|account| valid_account_id(&account.id) && seen.insert(account.id.clone()));
        if file.accounts.len() != before {
            changed = true;
        }
        if file.accounts.is_empty() {
            let id = allocate_numeric_id(&mut file, &root);
            file.accounts.push(AccountEntry::pending(id.clone()));
            file.active_id = id;
            changed = true;
        }
        if !file
            .accounts
            .iter()
            .any(|account| account.id == file.active_id)
        {
            file.active_id = file.accounts[0].id.clone();
            changed = true;
        }

        let registry = Self { root, file };
        // TDLib 数据目录也跟着换，等于把登录态弄丢。
        if changed || !existed {
            if let Err(error) = registry.save() {
                eprintln!("[accounts] 保存账户注册表失败: {error}");
            }
        }
        registry
    }

    pub fn records(&self) -> &[AccountEntry] {
        &self.file.accounts
    }

    pub fn record(&self, id: &str) -> Option<&AccountEntry> {
        self.file.accounts.iter().find(|account| account.id == id)
    }

    pub fn active_id(&self) -> &str {
        &self.file.active_id
    }

    pub fn active(&self) -> Option<&AccountEntry> {
        self.record(self.active_id())
    }

    pub fn account_dir(&self, id: &str) -> Option<PathBuf> {
        self.record(id)?;
        Some(account_dir(&self.root, id))
    }

    pub fn active_dir(&self) -> PathBuf {
        account_dir(&self.root, self.active_id())
    }

    /// 新账户 id：从 0 开始的纯数字，也是账户目录名。
    fn allocate_id(&mut self) -> String {
        allocate_numeric_id(&mut self.file, &self.root)
    }

    /// 账户级设置文件（资料 / 通知 / 隐私 / 存储 / 翻译 / 钱包 / AI 托管与工具等，见 settings::AccountSettings）。
    pub fn settings_path(&self, id: &str) -> Option<PathBuf> {
        self.account_dir(id)
            .map(|dir| dir.join(crate::settings::ACCOUNT_SETTINGS_FILE))
    }

    /// 本地头像文件；记录里只有文件名，换机器/换目录后仍然有效。
    pub fn avatar_path(&self, id: &str) -> Option<PathBuf> {
        let name = self.record(id)?.avatar.as_deref()?;
        self.account_dir(id).map(|dir| dir.join(name))
    }

    pub fn set_active(&mut self, id: &str) -> Result<(), String> {
        if self.record(id).is_none() {
            return Err(crate::i18n::tr_named(
                "own.appdata.account_not_found_id",
                &[("id", &id.to_string())],
            ));
        }
        self.file.active_id = id.to_owned();
        self.save()
    }

    pub fn add_pending(&mut self) -> Result<String, String> {
        self.add_pending_with_params(false, None, None)
    }

    pub fn add_pending_with_params(
        &mut self,
        use_test_dc: bool,
        api_id: Option<i64>,
        api_hash: Option<String>,
    ) -> Result<String, String> {
        let custom_api = api_id.is_some() || api_hash.is_some();
        if custom_api {
            let valid_id = api_id.map(|id| id > 0).unwrap_or(false);
            let valid_hash = api_hash.as_deref().map(valid_api_hash).unwrap_or(false);
            if !valid_id || !valid_hash {
                return Err(
                    "own.appdata.custom_api_id_and_hash_must_be_provided_together_and_the_hash_mu"
                        .to_owned(),
                );
            }
        } else if self.count_builtin_accounts() >= BUILTIN_API_LIMIT {
            return Err(crate::i18n::tr_named(
                "own.appdata.the_built_in_api_account_limit_builtin_api_limit_has_been_reache",
                &[("BUILTIN_API_LIMIT", &BUILTIN_API_LIMIT.to_string())],
            ));
        }
        let id = self.allocate_id();
        self.file.accounts.push(AccountEntry {
            id: id.clone(),
            use_test_dc: Some(use_test_dc),
            custom_api,
            api_id,
            api_hash,
            ..AccountEntry::default()
        });
        self.file.active_id = id.clone();
        self.save()?;
        Ok(id)
    }

    pub fn count_builtin_accounts(&self) -> usize {
        self.file
            .accounts
            .iter()
            .filter(|account| !account.custom_api)
            .count()
    }

    /// 「添加账户」时该复用哪个待登录账户（活动账户优先，否则最近的待登录记录）。
    pub fn pending_reuse(&self) -> PendingReuse {
        plan_pending_reuse(self.records(), self.active_id())
    }

    /// 除 `keep_id` 外所有待登录账户的 id（注册表顺序）。
    pub fn stale_pending_ids(&self, keep_id: &str) -> Vec<String> {
        stale_pending_ids(self.records(), keep_id)
    }

    pub fn set_tdlib_params(
        &mut self,
        id: &str,
        use_test_dc: bool,
        api_id: Option<i64>,
        api_hash: Option<String>,
    ) -> Result<(), String> {
        let custom_api = api_id.is_some() || api_hash.is_some();
        if custom_api {
            let valid_id = api_id.map(|id| id > 0).unwrap_or(false);
            let valid_hash = api_hash.as_deref().map(valid_api_hash).unwrap_or(false);
            if !valid_id || !valid_hash {
                return Err(
                    "own.appdata.custom_api_id_and_hash_must_be_provided_together_and_the_hash_mu"
                        .to_owned(),
                );
            }
        }
        let account = self
            .file
            .accounts
            .iter_mut()
            .find(|account| account.id == id)
            .ok_or_else(|| {
                crate::i18n::tr_named(
                    "own.appdata.account_not_found_id",
                    &[("id", &id.to_string())],
                )
            })?;
        account.use_test_dc = Some(use_test_dc);
        account.custom_api = custom_api;
        account.api_id = api_id;
        account.api_hash = api_hash;
        self.save()
    }

    pub fn mark_ready(&mut self, id: &str, phone: &str) -> Result<(), String> {
        let account = self
            .file
            .accounts
            .iter_mut()
            .find(|account| account.id == id)
            .ok_or_else(|| {
                crate::i18n::tr_named(
                    "own.appdata.account_not_found_id",
                    &[("id", &id.to_string())],
                )
            })?;
        account.logged_in = true;
        if !phone.is_empty() {
            account.phone = phone.to_owned();
        }
        self.save()
    }

    /// 登录后 / updateUser 时回写身份。phone 为空时保留旧值。
    pub fn update_profile(
        &mut self,
        id: &str,
        tg_id: Option<i64>,
        first_name: &str,
        last_name: &str,
        username: &str,
        phone: &str,
        accent: u8,
    ) -> Result<(), String> {
        let account = self
            .file
            .accounts
            .iter_mut()
            .find(|account| account.id == id)
            .ok_or_else(|| {
                crate::i18n::tr_named(
                    "own.appdata.account_not_found_id",
                    &[("id", &id.to_string())],
                )
            })?;
        let username = username.trim_start_matches('@');
        let next_phone = if phone.is_empty() {
            account.phone.clone()
        } else {
            phone.to_owned()
        };
        let next_tg = tg_id.or(account.tg_id);
        let changed = account.first_name != first_name
            || account.last_name != last_name
            || account.username != username
            || account.phone != next_phone
            || account.accent != accent
            || account.tg_id != next_tg
            || !account.logged_in;
        if !changed {
            return Ok(());
        }
        account.first_name = first_name.to_owned();
        account.last_name = last_name.to_owned();
        account.username = username.to_owned();
        account.phone = next_phone;
        account.accent = accent;
        account.logged_in = true;
        account.tg_id = next_tg;
        self.save()
    }

    /// 头像下载完成后记录本地文件名（相对账户目录）。
    pub fn set_avatar(&mut self, id: &str, avatar: Option<String>) -> Result<(), String> {
        let account = self
            .file
            .accounts
            .iter_mut()
            .find(|account| account.id == id)
            .ok_or_else(|| {
                crate::i18n::tr_named(
                    "own.appdata.account_not_found_id",
                    &[("id", &id.to_string())],
                )
            })?;
        if account.avatar == avatar {
            return Ok(());
        }
        account.avatar = avatar;
        self.save()
    }

    /// 头像落盘：把 TDLib 已经下载完成的头像文件复制进账户目录，并把文件名写进
    /// `accounts.json`（[AccountEntry::avatar] 只存文件名）。
    ///
    /// 先写临时文件再改名：中途失败不会在账户目录里留下半张 JPEG——头像一旦落盘就会被
    /// 反复读出来画，坏文件等于把头像永久画成灰边图。返回落盘后的绝对路径。
    pub fn store_avatar(&mut self, id: &str, source: &Path) -> Result<PathBuf, String> {
        let dir = self.account_dir(id).ok_or_else(|| {
            crate::i18n::tr_named(
                "own.appdata.account_not_found_id",
                &[("id", &id.to_string())],
            )
        })?;
        std::fs::create_dir_all(&dir).map_err(|error| format!("创建账户目录失败: {error}"))?;
        let dest = dir.join(AVATAR_FILE_NAME);
        if source != dest {
            let temp = dir.join(".avatar.jpg.tmp");
            std::fs::copy(source, &temp).map_err(|error| format!("复制头像失败: {error}"))?;
            std::fs::rename(&temp, &dest).map_err(|error| {
                let _ = std::fs::remove_file(&temp);
                crate::i18n::tr_named(
                    "own.appdata.failed_to_write_the_profile_photo_error",
                    &[("error", &error.to_string())],
                )
            })?;
        }
        self.set_avatar(id, Some(AVATAR_FILE_NAME.to_string()))?;
        Ok(dest)
    }

    /// 账户目录里是否已经有可读的头像副本（有就不必再让 TDLib 下载一次）。
    pub fn has_avatar(&self, id: &str) -> bool {
        self.avatar_path(id)
            .map(|path| path.is_file())
            .unwrap_or(false)
    }

    /// 只允许移除非活动账户；调用方负责删除对应的数据目录。
    pub fn remove(&mut self, id: &str) -> Result<(), String> {
        if self.active_id() == id {
            return Err("请先切换到其它账户".to_owned());
        }
        let before = self.file.accounts.len();
        self.file.accounts.retain(|account| account.id != id);
        if self.file.accounts.len() == before {
            return Err(crate::i18n::tr_named(
                "own.appdata.account_not_found_id",
                &[("id", &id.to_string())],
            ));
        }
        if self.file.accounts.is_empty() {
            let new_id = self.allocate_id();
            self.file
                .accounts
                .push(AccountEntry::pending(new_id.clone()));
            self.file.active_id = new_id;
        }
        self.save()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = self.root.join(FILE_NAME);
        let json = serde_json::to_vec_pretty(&self.file)
            .map_err(|error| format!("序列化账户注册表失败: {error}"))?;
        std::fs::create_dir_all(&self.root)
            .map_err(|error| format!("创建数据目录 {} 失败: {error}", self.root.display()))?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json)
            .map_err(|error| format!("写入 {} 失败: {error}", tmp.display()))?;
        // Windows 的 std::fs::rename 会替换已有目标（MoveFileEx + REPLACE_EXISTING）。
        // 不要先 remove_file：进程若在删除和改名之间退出，会留下“注册表不存在”的空窗，
        // 下次启动就会新建空账户并跳过已有目录，表现为账号掉线。
        std::fs::rename(&tmp, &path)
            .map_err(|error| format!("保存 {} 失败: {error}", path.display()))?;
        Ok(())
    }
}

/// 「添加账户」对着账户注册表的复用决策。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingReuse {
    /// 活动账户本身就是待登录账户：不用切换，直接进入登录页。
    Active,
    /// 切到这个待登录账户（注册表里最近的一条）。
    Switch(String),
    /// 没有可复用的待登录账户：走新建账户路径。
    CreateNew,
}

/// 选择可复用的待登录账户（纯函数）。
///
/// 活动账户优先（TDLib 槽位已经打开，不需要切换）；否则取注册表尾部最近的一条。
/// 只读注册表、不分配 id，所以反复调用结果不变（幂等），不会新建账户。
pub fn plan_pending_reuse(records: &[AccountEntry], active_id: &str) -> PendingReuse {
    if records
        .iter()
        .any(|account| account.id == active_id && !account.logged_in)
    {
        return PendingReuse::Active;
    }
    match records.iter().rev().find(|account| !account.logged_in) {
        Some(account) => PendingReuse::Switch(account.id.clone()),
        None => PendingReuse::CreateNew,
    }
}

/// 除 `keep_id` 外所有待登录账户的 id（纯函数，注册表顺序）。
///
/// 添加账户复用 `keep_id` 之后，这些记录都是历史残留：它们没有登录态，
/// 留着只会让账户切换器显示多个「未登录账户」。
pub fn stale_pending_ids(records: &[AccountEntry], keep_id: &str) -> Vec<String> {
    records
        .iter()
        .filter(|account| !account.logged_in && account.id != keep_id)
        .map(|account| account.id.clone())
        .collect()
}

/// 手机号码归一化：只保留数字。
///
/// 抹平 + 号 / 空格 / 连字符，这里只留数字，
/// 两侧都归一化后再比较，避免分组符号造成的漏判。
pub fn normalize_phone(value: &str) -> String {
    value.chars().filter(char::is_ascii_digit).collect()
}

/// `input` 是否就是 `existing` 这个已登录账户。
///
/// 判定是双向包含（`existing` 含 `input` 或反之），兼容用户少填 / 多填国家码的写法。
/// 两侧都要先经过 [normalize_phone]；任一为空一律不算命中（空串包含于任何号码，会误判）。
pub fn same_phone(input: &str, existing: &str) -> bool {
    let input = normalize_phone(input);
    let existing = normalize_phone(existing);
    !input.is_empty()
        && !existing.is_empty()
        && (existing.contains(&input) || input.contains(&existing))
}

/// 另一个已登录账户的摘要（重复登录提示用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateAccount {
    pub id: String,
    /// 昵称（空则回退为 @username / 号码 / #id，与切换器同一套文案）。
    pub name: String,
    /// @username 或号码，用于在提示里区分同名账户。
    pub subtitle: String,
}

/// 在注册表里找出「手机号与 `phone` 相同」的已登录账户。
///
/// 发 `setAuthenticationPhoneNumber` 之前的本地预检：命中就不再
/// 发号码，而是提示用户切到那个账户。**跳过测试 DC**（`use_test_dc`
/// 不同的账户各用一套服务器，号码可能撞车但不是同一个账号），`exclude` 用来排除
/// 当前正在登录的这个槽位自己。
pub fn find_duplicate_account(
    records: &[AccountEntry],
    phone: &str,
    use_test_dc: bool,
    exclude: &str,
) -> Option<DuplicateAccount> {
    records
        .iter()
        .find(|account| {
            account.logged_in
                && account.id != exclude
                && account.use_test_dc.unwrap_or(false) == use_test_dc
                && same_phone(phone, &account.phone)
        })
        .map(|account| DuplicateAccount {
            id: account.id.clone(),
            name: account.display_name(),
            subtitle: account.subtitle(),
        })
}

/// 是否要把这张头像重新落盘（账户切换页头像是幂等落盘的判定函数）。
///
/// - 未登录 / TDLib 没有给出可下载的 file（`file_id == 0`）：不落盘；
/// - 本地还没有副本：要落盘；
/// - 本地有副本，但内存里记录的那张 photo 不是这张：要覆盖；
/// - 本地有副本且版本一致：跳过——getMe / updateUser 会反复下发同一张头像，
///   没有这道判定就会每帧重复写盘。
pub fn avatar_save_needed(
    logged_in: bool,
    local_ready: bool,
    synced: Option<i32>,
    photo_file_id: i32,
) -> bool {
    if !logged_in || photo_file_id == 0 {
        return false;
    }
    !local_ready || synced != Some(photo_file_id)
}

/// 账户 id 就是 "<data_dir>/accounts/<id>" 的目录名，纯数字。
pub fn valid_account_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 20
        && id.bytes().all(|byte| byte.is_ascii_digit())
        && (id == "0" || !id.starts_with('0'))
}

fn valid_api_hash(hash: &str) -> bool {
    hash.len() == 32 && hash.chars().all(|c| c.is_ascii_hexdigit())
}

/// 所有账户（包括 v1 的 legacy 迁移后）都使用 "<root>/accounts/<id>"。
pub fn account_dir(root: &Path, id: &str) -> PathBuf {
    root.join(ACCOUNTS_DIR).join(id)
}

/// 分配下一个数字 id（0、1、2……），从 `next_id` 递增。
///
/// 跳过注册表里已占用的 id，也跳过磁盘上残留的同名目录：删除账户时目录会一起
/// 删掉，这里只是防止上次删除失败后新旧账户共用同一个 TDLib 目录。
fn allocate_numeric_id(file: &mut AccountsFile, root: &Path) -> String {
    loop {
        let id = file.next_id.to_string();
        file.next_id = file.next_id.saturating_add(1);
        if file.accounts.iter().any(|account| account.id == id) {
            continue;
        }
        if account_dir(root, &id).exists() {
            continue;
        }
        return id;
    }
}

/// v2 的 "account-<时间戳>-<序号>" → 数字 id，账户目录跟着改名。
///
/// 目录整体 rename，TDLib 库、files、账户设置和头像都在里面，登录态不丢。
fn normalize_account_ids(root: &Path, file: &mut AccountsFile) -> bool {
    let mut changed = false;
    let mut next_id = file.next_id;
    for account in &file.accounts {
        if let Ok(value) = account.id.parse::<u64>() {
            next_id = next_id.max(value.saturating_add(1));
        }
    }
    if next_id != file.next_id {
        file.next_id = next_id;
        changed = true;
    }
    for index in 0..file.accounts.len() {
        let old_id = file.accounts[index].id.clone();
        if valid_account_id(&old_id) {
            continue;
        }
        let new_id = allocate_numeric_id(file, root);
        file.accounts[index].id = new_id.clone();
        if file.active_id == old_id {
            file.active_id = new_id.clone();
        }
        move_account_dir(root, &old_id, &new_id);
        changed = true;
    }
    changed
}

/// 单个账户目录整体改名；目标意外存在时只搬内容，不覆盖已有文件。
fn move_account_dir(root: &Path, old_id: &str, new_id: &str) {
    if !safe_dir_component(old_id) {
        return;
    }
    let from = account_dir(root, old_id);
    if !from.exists() {
        return;
    }
    let to = account_dir(root, new_id);
    if !to.exists() && std::fs::rename(&from, &to).is_ok() {
        return;
    }
    if let Err(error) = merge_move_dir(&from, &to) {
        eprintln!("[accounts] 账户目录 {old_id} -> {new_id} 改名失败: {error}");
    }
}

/// 旧 id 来自注册表文件，改名之前先确认它只是单个安全目录名。
fn safe_dir_component(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

fn root_has_account_data(root: &Path) -> bool {
    // 只认真正的 TDLib 数据：GPUI v1 的 db.sqlite、web 的 tdlib_db、或旧文件目录。
    // 不能只看 TDLib 目录非空——旧版迁移后还可能留下 TDLib/accounts（其它账户），
    // 那不是本账户的数据，误搬会把别人的库塞进当前账户。
    let tdlib = root.join("TDLib");
    tdlib.join("db.sqlite").exists()
        || tdlib.join("tdlib_db").is_dir()
        || dir_nonempty(&crate::paths::files_dir(root))
}

fn dir_nonempty(path: &Path) -> bool {
    std::fs::read_dir(path)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false)
}

/// 把 v1 根目录布局（以及旧版 TDLib 布局）一次性搬进账户目录。
fn migrate_layout(root: &Path, file: &mut AccountsFile) -> bool {
    let mut changed = false;
    let mut pending_root = root_has_account_data(root);

    for index in 0..file.accounts.len() {
        if file.accounts[index].id != LEGACY_ACCOUNT_ID {
            continue;
        }
        let new_id = allocate_numeric_id(file, root);
        if pending_root {
            match move_root_account_data(root, &new_id) {
                Ok(()) => pending_root = false,
                Err(error) => eprintln!("[accounts] 迁移旧数据到 {new_id} 失败: {error}"),
            }
        }
        let old_id = std::mem::replace(&mut file.accounts[index].id, new_id.clone());
        if file.active_id == old_id {
            file.active_id = new_id;
        }
        changed = true;
    }

    if pending_root {
        // 没有 legacy 记录，但根目录还有旧数据：并到活动账户（没有账户就新建）。
        let existing = file
            .accounts
            .iter()
            .find(|account| account.id == file.active_id)
            .or_else(|| file.accounts.first())
            .map(|account| account.id.clone());
        let target = match existing {
            Some(id) => id,
            None => {
                let id = allocate_numeric_id(file, root);
                file.accounts.push(AccountEntry::pending(id.clone()));
                if file.active_id.is_empty() {
                    file.active_id = id.clone();
                }
                id
            }
        };
        match move_root_account_data(root, &target) {
            Ok(()) => changed = true,
            Err(error) => eprintln!("[accounts] 迁移根目录数据到 {target} 失败: {error}"),
        }
    }
    changed
}

/// 根目录旧数据 → "<root>/accounts/<id>/TDLib" + "files"。
///
/// 同时兼容两种历史布局：
/// - GPUI v1："<root>/TDLib/db.sqlite"、"<root>/files/..."
/// - web："<root>/TDLib/tdlib_db/db.sqlite"、"<root>/TDLib/tdlib_files/..."
fn move_root_account_data(root: &Path, id: &str) -> std::io::Result<()> {
    let target = account_dir(root, id);
    std::fs::create_dir_all(&target)?;
    let root_tdlib = root.join("TDLib");
    let target_db = target.join("TDLib");

    if root_tdlib.join("db.sqlite").exists() {
        merge_move_dir(&root_tdlib, &target_db)?;
    } else if root_tdlib.join("tdlib_db").is_dir() {
        merge_move_dir(&root_tdlib.join("tdlib_db"), &target_db)?;
        let web_files = root_tdlib.join("tdlib_files");
        if web_files.is_dir() {
            merge_move_dir(&web_files, &crate::paths::files_dir(&target))?;
        }
    }

    let root_files = crate::paths::files_dir(root);
    if dir_nonempty(&root_files) {
        merge_move_dir(&root_files, &crate::paths::files_dir(&target))?;
    }
    // 只删搬空的旧目录；还有内容（例如别的账户的数据）就原样保留。
    let _ = std::fs::remove_dir(&root_tdlib);
    let _ = std::fs::remove_dir(&root_files);
    Ok(())
}

fn merge_move_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
    if !dst.exists() {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if std::fs::rename(src, dst).is_ok() {
            return Ok(());
        }
    }
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            if to.exists() {
                merge_move_dir(&from, &to)?;
            } else {
                std::fs::rename(&from, &to)?;
            }
        } else if !to.exists() {
            std::fs::rename(&from, &to)?;
        }
    }
    let _ = std::fs::remove_dir(src);
    Ok(())
}

fn backup_corrupt(path: &Path) {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let backup = path.with_extension(format!("json.corrupt-{stamp}"));
    if let Err(error) = std::fs::rename(path, &backup) {
        eprintln!("[accounts] 备份损坏文件失败: {error}");
    }
}
