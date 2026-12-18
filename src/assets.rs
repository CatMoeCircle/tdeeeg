//! 运行时资源目录：`assets/` 和 `bin/` 的原生依赖一样，作为独立文件夹
//! 随包分发，不再用 `include_bytes!` / `include_str!` 编进 exe / .so。
//!
//! 发布布局（三平台一致，仓库 `assets/` 由 `packaging/` 原样拷进发布目录）：
//!
//! ```text
//! tdeeeg/
//!   tdeeeg(.exe)
//!   assets/                  ← 图标 / 字体 / TGS / shader / 模型 / 语言包 / 语言识别模型
//!   bin/tdjson.dll ...       ← 原生依赖（查找规则见 src/paths.rs::native_file）
//! ```
//!
//! 查找顺序：`<exe>/assets/…` → `<exe>/bin/assets/…`
//! →（macOS）`<exe>/../Resources/assets/…`
//! →（debug 构建）`$CARGO_MANIFEST_DIR/assets/…` 与 `./assets/…`。
//!
//! Android 上没有「exe 同级目录」：资源打进 APK 的 `assets/`（aapt2 `-A assets`），
//! 由 `android_main` 注入的 `AAssetManager` 读取。key 与桌面完全一致（同样以
//! `assets/` 开头），调用方不需要按平台分叉。
//!
//! 读取结果按 key 缓存在进程内并返回 `'static`：字体、纹理、着色器都要静态生命周期；
//! 每个文件只在第一次访问时读一次（`Box::leak` 泄漏的正是这份只读缓存，大小等于原
//! 资源体积），之后不再碰磁盘 / AssetManager。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

#[cfg(not(target_os = "android"))]
use std::path::PathBuf;

/// 启动自检要求必须存在的资源：缺任何一个界面都会明显残缺，启动时集中报一次。
const REQUIRED: &[&str] = &[
    "assets/fonts/tgico.ttf",
    "assets/fonts/telegram.ttf",
    "assets/fonts/apple.ttf",
    "assets/app/icon-512.png",
    "assets/lang/unigram-en.json",
    "assets/lang/own-en.json",
    "assets/lang/zh-to-key.json",
    "assets/locales/zh-CN.json",
    "assets/data/emoji-catalog.json",
    "assets/langdetect/language_detector.tflite",
];

/// key → 字节（`None` = 找过但读不到，缓存下来避免反复刷日志）。
type Cache = Mutex<HashMap<&'static str, Option<&'static [u8]>>>;

fn cache() -> &'static Cache {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 按 key 取资源字节。
///
/// 读不到时打印一次错误并返回空切片，由调用方各自的降级路径收尾（H12 / V3：内置资源
/// 解不开不许 panic）。key 必须是字面量：缓存条目的键就是它。
pub fn bytes(key: &'static str) -> &'static [u8] {
    // 锁 poisoning 只可能来自别的线程 panic，缓存本身仍可用：取回内部值继续用。
    let mut map = match cache().lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(slot) = map.get(key) {
        return slot.unwrap_or(&[]);
    }
    let loaded = load(key);
    map.insert(key, loaded);
    loaded.unwrap_or(&[])
}

/// 按 key 取资源文本（JSON / 着色器源码 / 密钥表）；非 UTF-8 时返回空串。
pub fn text(key: &'static str) -> &'static str {
    match std::str::from_utf8(bytes(key)) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("[assets] 资源 {key} 不是合法 UTF-8：{error}");
            ""
        }
    }
}

fn load(key: &'static str) -> Option<&'static [u8]> {
    let data = read(key)?;
    // 缓存要活到进程结束：泄漏的正是这份只读资源（每个 key 一次）。
    Some(Box::leak(data.into_boxed_slice()))
}

/// 资源是否就位（不做缓存，只判断存在）。
#[cfg(not(target_os = "android"))]
pub fn exists(key: &str) -> bool {
    search_roots().iter().any(|root| root.join(key).is_file())
}

/// 资源是否在 APK 的 `assets/` 里。
#[cfg(target_os = "android")]
pub fn exists(key: &str) -> bool {
    let Some(manager) = asset_manager() else {
        return false;
    };
    // AAssetManager 的根就是 APK 的 assets/：key 带的前缀要去掉，否则会找 assets/assets/…。
    let path = android_asset_path(key);
    let Ok(name) = std::ffi::CString::new(path) else {
        return false;
    };
    manager.open(&name).is_some()
}

/// 启动自检：`false` = 资源目录没就位或关键文件缺失，返回可直接写进日志的说明。
///
/// 发布包里出现这个说明，就表示 `assets/` 没有随包分发（或用户删掉了）：
/// 界面会大面积降级成占位图 / 图标兜底，但进程不崩。
pub fn startup_check() -> Option<String> {
    let missing: Vec<&str> = REQUIRED
        .iter()
        .copied()
        .filter(|key| !exists(key))
        .collect();
    if missing.is_empty() {
        return None;
    }
    Some(format!(
        "资源目录不完整：缺 {} 项（{}）——发布包应带 assets/ 目录，见 packaging/README.md",
        missing.len(),
        missing.join(", ")
    ))
}

// ── 桌面：从文件系统读 ─────────────────────────────────────────

#[cfg(not(target_os = "android"))]
fn read(key: &str) -> Option<Vec<u8>> {
    let roots = search_roots();
    for root in roots {
        let candidate = root.join(key);
        match std::fs::read(&candidate) {
            Ok(data) => return Some(data),
            // 这条根目录没有这个文件：继续试下一个（正常的查找流程，不报错）。
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => eprintln!("[assets] 读取 {} 失败：{error}", candidate.display()),
        }
    }
    let searched: Vec<String> = roots
        .iter()
        .map(|root| root.join(key).display().to_string())
        .collect();
    eprintln!(
        "[assets] 找不到资源 {key}（已查找：{}）",
        searched.join(" | ")
    );
    None
}

/// 资源查找根目录（key 自带 `assets/`，所以根是它的父目录）。
#[cfg(not(target_os = "android"))]
fn search_roots() -> &'static [PathBuf] {
    static ROOTS: OnceLock<Vec<PathBuf>> = OnceLock::new();
    ROOTS.get_or_init(|| {
        let exe = crate::paths::exe_dir();
        // 发布包：<exe>/assets；bin/assets 兼容把资源跟原生依赖放一起的部署习惯。
        let mut roots = vec![exe.clone(), exe.join("bin")];
        // macOS 的 .app：可执行文件在 Contents/MacOS/，资源随包放 Contents/Resources/。
        #[cfg(target_os = "macos")]
        roots.push(exe.join("../Resources"));
        // 开发构建：exe 在 target/<profile>/，资源在仓库根目录（与 cwd 无关）。
        #[cfg(debug_assertions)]
        {
            roots.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")));
            roots.push(PathBuf::from("."));
        }
        roots
    })
}

// ── Android：从 APK 的 assets/ 读 ──────────────────────────────

#[cfg(target_os = "android")]
static ASSET_MANAGER: OnceLock<ndk::asset::AssetManager> = OnceLock::new();

#[cfg(target_os = "android")]
fn asset_manager() -> Option<&'static ndk::asset::AssetManager> {
    ASSET_MANAGER.get()
}

/// 注入 APK 的 AssetManager（`android_main` 启动最早期调用一次，早于任何资源读取）。
#[cfg(target_os = "android")]
pub fn set_asset_manager(manager: ndk::asset::AssetManager) {
    if ASSET_MANAGER.set(manager).is_err() {
        eprintln!("[assets] AssetManager 已注入过，本次忽略");
    }
}

/// 把桌面的资源 key（`assets/fonts/x.ttf`）转成 AAssetManager 认识的相对路径。
///
/// APK 里 `assets/` 就是 AssetManager 的根，传 `assets/fonts/x.ttf` 会去找
/// `assets/assets/fonts/x.ttf`（必然不存在），所以必须剥掉这一层前缀。
#[cfg(target_os = "android")]
fn android_asset_path(key: &str) -> &str {
    key.strip_prefix("assets/").unwrap_or(key)
}

#[cfg(target_os = "android")]
fn read(key: &str) -> Option<Vec<u8>> {
    use std::io::Read as _;

    let Some(manager) = asset_manager() else {
        eprintln!(
            "[assets] AssetManager 未注入，读不到 {key}（应在 android_main 里 set_asset_manager）"
        );
        return None;
    };
    let name = std::ffi::CString::new(android_asset_path(key))
        .map_err(|error| eprintln!("[assets] 资源 key 含 NUL：{error}"))
        .ok()?;
    let Some(mut asset) = manager.open(&name) else {
        eprintln!("[assets] APK 里找不到资源 {key}（检查 packaging/package-android.sh 的 -A）");
        return None;
    };
    let mut data = Vec::with_capacity(asset.length());
    match asset.read_to_end(&mut data) {
        Ok(_) => Some(data),
        Err(error) => {
            eprintln!("[assets] 读取 APK 资源 {key} 失败：{error}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 关键资源必须能在开发目录里读到（cargo test 的 cwd 就是仓库根）。
    #[test]
    fn required_assets_are_present() {
        for key in REQUIRED {
            assert!(exists(key), "缺少资源 {key}");
        }
        assert!(startup_check().is_none(), "启动自检应通过");
    }

    /// 同一个 key 读两次拿到的是同一块内存（缓存生效），内容非空。
    #[test]
    fn bytes_are_cached_and_non_empty() {
        let first = bytes("assets/app/icon-512.png");
        let second = bytes("assets/app/icon-512.png");
        assert!(!first.is_empty());
        assert_eq!(first.as_ptr(), second.as_ptr());
    }

    /// 不存在的 key：返回空切片并缓存失败结果，不 panic。
    #[test]
    fn missing_asset_is_empty_not_panicking() {
        assert!(bytes("assets/__does_not_exist__.bin").is_empty());
        assert!(!exists("assets/__does_not_exist__.bin"));
    }
}
