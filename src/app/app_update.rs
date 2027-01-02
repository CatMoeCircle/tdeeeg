//! 应用更新检查：按订阅通道拉取 GitHub Release 的 `latest.json`，与当前版本比较，
//! 有更新时在标题栏显示提示胶囊。
//!
//! - 通道 `releases`（默认）：只认正式版，读 `releases/latest/download/latest.json`。
//! - 通道 `rc`：含预发布，读 GitHub Releases API 列表里最新的非草稿版本，
//!   再从它的资产里取 `latest.json`。
//!
//! 网络请求全部在后台线程做，结果经 `mpsc` 回传，UI 线程只轮询结果，不阻塞绘制。
//! 这里只负责「发现新版本」；下载安装由用户点胶囊打开 Release 页面自行完成。

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use eframe::egui;

/// 项目仓库（与 `ui::pages::message::raw::PROJECT_REPO_URL` 同一地址）。
pub const REPO_URL: &str = "https://github.com/CatMoeCircle/tdeeeg";

/// 当前编译进二进制的应用版本（Cargo.toml 的 version）。
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// 一次检查的结果：有新版本时是目标版本号，没有则 None。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateFound {
    /// 远端最新版本号（已去掉前导 `v`）。
    pub version: String,
    /// 该版本对应的 Release 页面地址，供点击胶囊打开。
    pub page_url: String,
}

/// 后台检查的结局：给 UI 区分「有新版本」「已是最新」「失败」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckOutcome {
    /// 发现比当前新的版本。
    Available(UpdateFound),
    /// 没有更新。
    UpToDate,
    /// 网络 / 解析失败。
    Failed(String),
}

/// 一次检查的来源：自动检查失败时保持安静，手动点「检查更新」才给用户反馈。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckTrigger {
    Auto,
    Manual,
}

/// 在飞的检查任务。结果只收一次。
#[derive(Default)]
pub struct UpdateCheck {
    rx: Option<Receiver<(CheckOutcome, CheckTrigger)>>,
    /// 最近一次检查完成后的结果（有新版本才有值；「无更新」也清空它）。
    pub available: Option<UpdateFound>,
    /// 上次发起检查时的 (通道, 是否开启检查) 快照；设置变化时据此重查。
    last_request: Option<(bool, bool)>,
    /// 最近一次失败的原因。
    pub last_error: Option<String>,
    /// 手动检查完成后，下个 tick 要展示给用户的反馈（自动检查不填）。
    pub manual_result: Option<CheckOutcome>,
    /// 最近一帧拿到的 egui ctx：手动检查的调用点没有 ctx，借它唤醒后台结果。
    ctx: Option<egui::Context>,
    /// 截图调试钩子注入的状态：固定住，不让真实自动检查覆盖（只 debug 构建有）。
    #[cfg(debug_assertions)]
    demo_pinned: bool,
}

impl UpdateCheck {
    /// 每帧轮询：收后台结果。返回是否拿到新结果（需要重绘）。
    pub fn poll(&mut self, ctx: &egui::Context) -> bool {
        self.ctx = Some(ctx.clone());
        let Some(rx) = self.rx.as_ref() else {
            return false;
        };
        match rx.try_recv() {
            Ok((outcome, trigger)) => {
                self.rx = None;
                // 手动检查要把结局留到下一帧弹反馈，所以先留一份副本再消费。
                // UpdateFound 只有两个短字符串，且只在这条用户触发的路径上复制。
                if trigger == CheckTrigger::Manual {
                    self.manual_result = Some(outcome.clone());
                }
                match outcome {
                    CheckOutcome::Available(found) => {
                        self.available = Some(found);
                        self.last_error = None;
                    }
                    CheckOutcome::UpToDate => {
                        self.available = None;
                        self.last_error = None;
                    }
                    CheckOutcome::Failed(error) => {
                        self.last_error = Some(error);
                    }
                }
                true
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => {
                self.rx = None;
                self.last_error = Some("更新检查线程提前退出".to_owned());
                true
            }
        }
    }

    /// 是否正在检查。
    pub fn checking(&self) -> bool {
        self.rx.is_some()
    }

    /// 截图调试钩子（`TD_UPDATE_DEMO=<版本>`）：直接写入一个「发现新版本」状态，
    /// 不发起网络请求；只在 debug 构建存在（H8）。
    #[cfg(debug_assertions)]
    pub fn inject_demo(&mut self, version: String) {
        let page_url = format!("{REPO_URL}/releases/tag/v{version}");
        self.available = Some(UpdateFound { version, page_url });
        self.demo_pinned = true;
    }

    /// 按设置决定是否发起一次检查：检查关闭不查；通道变了 / 首次开启时重查。
    /// 手动检查（[`Self::force_start_manual`]）不影响这个快照：它自己负责结果反馈，
    /// 自动检查是否再发仍只看 (通道, 开关)。
    /// 返回是否新发起了请求。
    pub fn maybe_start(&mut self, ctx: &egui::Context, check_enabled: bool, rc: bool) -> bool {
        #[cfg(debug_assertions)]
        if self.demo_pinned {
            return false;
        }
        if !check_enabled {
            // 关掉自动检查：只停止自动发起，不清掉已经查到的版本——
            // 用户手动点「检查更新」拿到的结果要能继续显示提示。
            self.last_request = None;
            return false;
        }
        let request = (rc, check_enabled);
        if self.rx.is_some() {
            // 有任务在飞：等它回来再按最新设置决定要不要重查。
            return false;
        }
        if self.last_request == Some(request) {
            return false;
        }
        self.start(ctx, rc, CheckTrigger::Auto);
        true
    }

    /// 手动重新检查（设置页「检查更新」）：没有 egui ctx 时借最近一帧的。
    pub fn force_start_manual(&mut self, rc: bool) {
        self.rx = None;
        if let Some(ctx) = self.ctx.clone() {
            self.start(&ctx, rc, CheckTrigger::Manual);
        } else {
            // 还没渲染过任何一帧（极端情况）：等下一帧 tick 按通道变化自动补查。
            self.last_request = None;
        }
    }

    fn start(&mut self, ctx: &egui::Context, rc: bool, trigger: CheckTrigger) {
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        // 自动检查才记「上次请求快照」；手动检查不改变自动检查的判定。
        if trigger == CheckTrigger::Auto {
            self.last_request = Some((rc, true));
        }
        let current = CURRENT_VERSION.to_owned();
        // egui::Context 是 Send + Sync：后台线程拿一份 clone，结果回来时主动唤醒 UI。
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("app-update-check".to_owned())
            .spawn(move || {
                let outcome = run_check(rc, &current);
                let _ = tx.send((outcome, trigger));
                ctx.request_repaint();
            });
        if let Err(error) = spawned {
            self.rx = None;
            self.last_error = Some(format!("启动更新检查线程失败: {error}"));
        }
    }
}

impl crate::app::App {
    /// 每帧调用：已登录主界面后按设置发起检查，并收后台结果（有新结果请求重绘）。
    pub(crate) fn update_check_tick(&mut self, ctx: &egui::Context) {
        if self.view != crate::auth::AuthView::Main {
            return;
        }
        if self.app_update.poll(ctx) {
            self.report_manual_update_result();
            ctx.request_repaint();
        }
        let enabled = self.settings.advanced.update_check;
        let rc = self.settings.advanced.update_rc;
        let _ = self.app_update.maybe_start(ctx, enabled, rc);
    }

    /// 高级页「检查更新」按钮：立即发起一次检查（结果回来时由
    /// [`Self::report_manual_update_result`] 弹出可见反馈）。
    /// 调用点在设置页命令分发，拿不到 egui ctx；后台线程完成时会自行 `request_repaint`。
    pub(crate) fn update_check_from_settings(&mut self) {
        let rc = self.settings.advanced.update_rc;
        self.app_update.force_start_manual(rc);
    }

    /// 手动检查的结果反馈（自动检查失败保持安静，避免启动即打扰）。
    fn report_manual_update_result(&mut self) {
        let Some(outcome) = self.app_update.manual_result.take() else {
            return;
        };
        match outcome {
            CheckOutcome::Available(found) => {
                let text = crate::i18n::tr_named(
                    "own.common.update_available_version",
                    &[("version", &found.version)],
                );
                crate::ui::components::toast::success(text);
            }
            CheckOutcome::UpToDate => {
                crate::ui::components::toast::success(crate::i18n::tr_owned(
                    "own.common.up_to_date",
                ));
            }
            CheckOutcome::Failed(error) => {
                eprintln!("[update] 检查更新失败: {error}");
                crate::ui::components::toast::error(crate::i18n::tr_owned(
                    "own.common.update_check_failed",
                ));
            }
        }
    }

    /// 点顶部栏更新胶囊：打开对应 Release 页面，由用户自行下载安装。
    pub(crate) fn open_update_page(&mut self, ctx: &egui::Context) {
        let Some(found) = self.app_update.available.as_ref() else {
            return;
        };
        let url = found.page_url.clone();
        Self::open_external_link(ctx, &url);
    }
}

/// 后台线程入口：按通道拿最新版本，比较后返回结果。
fn run_check(rc: bool, current: &str) -> CheckOutcome {
    let manifest = match fetch_manifest(rc) {
        Ok(manifest) => manifest,
        Err(error) => {
            eprintln!("[update] 检查更新失败: {error}");
            return CheckOutcome::Failed(error);
        }
    };
    if is_newer(&manifest.version, current) {
        CheckOutcome::Available(UpdateFound {
            version: manifest.version,
            page_url: manifest.page_url,
        })
    } else {
        CheckOutcome::UpToDate
    }
}

/// 清单里我们关心的字段。
struct Manifest {
    version: String,
    page_url: String,
}

fn http_agent() -> Result<ureq::Agent, String> {
    Ok(ureq::AgentBuilder::new()
        .user_agent(&crate::ai::user_agent())
        .timeout_connect(Duration::from_secs(5))
        .timeout(Duration::from_secs(15))
        .build())
}

fn get_json(agent: &ureq::Agent, url: &str) -> Result<serde_json::Value, String> {
    let response = agent
        .get(url)
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|error| match error {
            ureq::Error::Status(status, _) => format!("HTTP {status}: {url}"),
            other => format!("网络错误: {other}"),
        })?;
    let text = response
        .into_string()
        .map_err(|error| format!("读取响应失败: {error}"))?;
    serde_json::from_str(&text).map_err(|error| format!("解析 JSON 失败: {error}"))
}

/// 从 `latest.json` 的对象里取 version / page_url。
fn parse_manifest(value: &serde_json::Value) -> Result<Manifest, String> {
    let version = value
        .get("version")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "latest.json 缺少 version".to_owned())?;
    // 没有显式页面地址时退回仓库的 releases 页。
    let page_url = value
        .get("page_url")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{REPO_URL}/releases"));
    Ok(Manifest {
        version: version.trim_start_matches('v').to_owned(),
        page_url,
    })
}

/// 按通道取最新版本的清单。
fn fetch_manifest(rc: bool) -> Result<Manifest, String> {
    let agent = http_agent()?;
    if rc {
        // 预发布通道：GitHub Releases API 按创建时间倒序，取第一个非草稿版本。
        let list = get_json(
            &agent,
            &format!("https://api.github.com/repos/{{CatMoeCircle/tdeeeg}}/releases?per_page=10"),
        )?;
        let releases = list
            .as_array()
            .ok_or_else(|| "releases 响应不是数组".to_owned())?;
        let release = releases
            .iter()
            .find(|release| {
                !release
                    .get("draft")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false)
            })
            .ok_or_else(|| "没有可用的 Release".to_owned())?;
        let tag = release
            .get("tag_name")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .ok_or_else(|| "Release 缺少 tag_name".to_owned())?;
        let version = tag.trim_start_matches('v').to_owned();
        let page_url = release
            .get("html_url")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{REPO_URL}/releases/tag/{tag}"));
        // 该 Release 的 latest.json 资产地址（没有也能比较版本，只是没有页面地址）。
        let manifest_url = release
            .get("assets")
            .and_then(serde_json::Value::as_array)
            .and_then(|assets| {
                assets.iter().find_map(|asset| {
                    let name = asset.get("name").and_then(serde_json::Value::as_str)?;
                    if name == "latest.json" {
                        asset
                            .get("browser_download_url")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_owned)
                    } else {
                        None
                    }
                })
            });
        if let Some(url) = manifest_url {
            if let Ok(value) = get_json(&agent, &url) {
                if let Ok(mut manifest) = parse_manifest(&value) {
                    if manifest.version.is_empty() {
                        manifest.version = version;
                    }
                    if manifest.page_url == format!("{REPO_URL}/releases") {
                        manifest.page_url = page_url;
                    }
                    return Ok(manifest);
                }
            }
        }
        return Ok(Manifest { version, page_url });
    }
    let value = get_json(
        &agent,
        &format!("{REPO_URL}/releases/latest/download/latest.json"),
    )?;
    let mut manifest = parse_manifest(&value)?;
    if manifest.page_url == format!("{REPO_URL}/releases") {
        manifest.page_url = format!("{REPO_URL}/releases/tag/v{}", manifest.version);
    }
    Ok(manifest)
}

/// `remote` 是否比 `current` 新（语义化版本比较，预发布视为低于同号正式版）。
pub fn is_newer(remote: &str, current: &str) -> bool {
    match (parse_version(remote), parse_version(current)) {
        (Some(remote), Some(current)) => remote > current,
        _ => false,
    }
}

/// 解析版本号：`主.次.修订[-预发布]`；预发布段按 semver 规则比较。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Version {
    major: u64,
    minor: u64,
    patch: u64,
    /// 预发布标识（如 `rc2`、`beta.1`）；空 = 正式版，正式版比同号预发布新。
    pre: Vec<PrePart>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PrePart {
    Numeric(u64),
    Text(String),
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        match (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch)) {
            Ordering::Equal => {}
            order => return order,
        }
        match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, true) => return Ordering::Equal,
            (true, false) => return Ordering::Greater,
            (false, true) => return Ordering::Less,
            (false, false) => {}
        }
        for (left, right) in self.pre.iter().zip(other.pre.iter()) {
            let order = match (left, right) {
                (PrePart::Numeric(a), PrePart::Numeric(b)) => a.cmp(b),
                (PrePart::Numeric(_), PrePart::Text(_)) => Ordering::Less,
                (PrePart::Text(_), PrePart::Numeric(_)) => Ordering::Greater,
                (PrePart::Text(a), PrePart::Text(b)) => a.cmp(b),
            };
            if order != Ordering::Equal {
                return order;
            }
        }
        self.pre.len().cmp(&other.pre.len())
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

fn parse_version(raw: &str) -> Option<Version> {
    let raw = raw.trim().trim_start_matches('v');
    let (core, pre) = match raw.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (raw, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let pre = pre
        .map(|text| {
            text.split('.')
                .filter(|part| !part.is_empty())
                .map(|part| match part.parse::<u64>() {
                    Ok(number) => PrePart::Numeric(number),
                    Err(_) => PrePart::Text(part.to_owned()),
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Version {
        major,
        minor,
        patch,
        pre,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_comparison() {
        assert!(is_newer("0.3.0", "0.2.6"));
        assert!(is_newer("0.4.0", "0.3.0"));
        assert!(!is_newer("0.3.0", "0.3.0"));
        assert!(!is_newer("0.2.6", "0.3.0"));
        // 预发布低于同号正式版，但高于更旧的版本。
        assert!(is_newer("0.3.0-rc2", "0.2.6"));
        assert!(is_newer("0.3.0", "0.3.0-rc2"));
        assert!(is_newer("0.3.0-rc2", "0.3.0-rc"));
        assert!(!is_newer("0.3.0-rc", "0.3.0-rc2"));
        assert!(!is_newer("0.3.0-rc2", "0.3.0-rc2"));
        assert!(is_newer("0.3.0-beta.2", "0.3.0-alpha.9"));
        assert!(!is_newer("not a version", "0.3.0"));
        assert!(!is_newer("0.4.0", "not a version"));
        assert!(is_newer("v0.4.0", "0.3.0"));
    }

    #[test]
    fn manifest_parsing() {
        let value = serde_json::json!({
            "version": "v0.4.0",
            "page_url": "https://example.invalid/releases/tag/v0.4.0",
            "platforms": {}
        });
        let manifest = parse_manifest(&value).expect("parse");
        assert_eq!(manifest.version, "0.4.0");
        assert_eq!(
            manifest.page_url,
            "https://example.invalid/releases/tag/v0.4.0"
        );

        let value = serde_json::json!({ "version": "0.4.0" });
        let manifest = parse_manifest(&value).expect("parse");
        assert_eq!(manifest.page_url, format!("{REPO_URL}/releases"));
        assert!(parse_manifest(&serde_json::json!({})).is_err());
    }
}
