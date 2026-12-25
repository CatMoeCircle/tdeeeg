//! 消息资源「保存到下载」的落盘实现：Android 复制到公共下载目录，桌面写入系统下载目录。

use super::*;
use crate::ui::components::toast;

impl App {
    /// 右键「保存到下载」的落点：再次按消息 id + file_id 校验本地文件，
    /// 不信任菜单打开时的快照（文件可能已被清理或消息已切换）。
    pub(crate) fn save_message_file_to_downloads(&mut self, message_id: i64, file_id: i32) {
        let Some(message) = self.viewer_message(message_id) else {
            toast::error("own.overlays.the_local_file_no_longer_exists");
            return;
        };
        let Some(file) = crate::store::message::downloadable_file(&message) else {
            toast::error("own.overlays.the_local_file_no_longer_exists");
            return;
        };
        if file.file_id != file_id {
            eprintln!(
                "[save] 消息 {message_id} 的可保存文件已变化：菜单 {file_id}，当前 {}",
                file.file_id
            );
            toast::error("own.common.save_failed");
            return;
        }

        #[cfg(target_os = "android")]
        {
            if let Err(error) =
                crate::app_lifecycle::save_to_android_downloads(&file.local_path, &file.file_name)
            {
                eprintln!(
                    "[save] 无法启动 Android 保存到下载：{error}（{}）",
                    file.local_path.display()
                );
                toast::error("own.common.save_failed");
            }
        }

        #[cfg(not(target_os = "android"))]
        match save_local_file_to_downloads(&file.local_path, &file.file_name) {
            Ok(target) => {
                let path = target.display().to_string();
                toast::success(crate::i18n::tr_fmt("own.overlays.saved_to", &[path]));
            }
            Err(error) => {
                eprintln!(
                    "[save] 保存到下载失败：{error}（{}）",
                    file.local_path.display()
                );
                toast::error("own.common.save_failed");
            }
        }
    }
}

/// 桌面「保存到下载」：直接写入系统 Downloads 目录，不覆盖同名文件。
#[cfg(not(target_os = "android"))]
fn save_local_file_to_downloads(
    source: &std::path::Path,
    suggested_name: &str,
) -> Result<std::path::PathBuf, String> {
    if !source.is_file() {
        return Err("source_missing".to_owned());
    }
    let dir = dirs::download_dir().ok_or_else(|| "downloads_dir_unavailable".to_owned())?;
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("create downloads dir failed: {error}"))?;
    let name = safe_file_name(suggested_name, source);
    let target = unique_download_path(&dir, &name);
    std::fs::copy(source, &target)
        .map(|_| target)
        .map_err(|error| format!("copy to downloads failed: {error}"))
}

/// 过滤文件名里的路径分隔符与平台非法字符，避免目录穿越。
#[cfg(any(not(target_os = "android"), test))]
fn safe_file_name(suggested_name: &str, source: &std::path::Path) -> String {
    let base = suggested_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(suggested_name);
    let mut name = sanitize_file_name(base);
    if name.is_empty() {
        let source_name = source
            .file_name()
            .map(|name| name.to_string_lossy())
            .unwrap_or_default();
        name = sanitize_file_name(&source_name);
    }
    if name.is_empty() {
        "file".to_owned()
    } else {
        name
    }
}

#[cfg(any(not(target_os = "android"), test))]
fn sanitize_file_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| {
            if ch == '\0'
                || ch < '\u{20}'
                || matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
            {
                '_'
            } else {
                ch
            }
        })
        .take(200)
        .collect();
    cleaned.trim().trim_matches('.').trim().to_owned()
}

/// 同名时用 `name (1).ext` 递增，绝不覆盖已有下载。
#[cfg(any(not(target_os = "android"), test))]
fn unique_download_path(dir: &std::path::Path, file_name: &str) -> std::path::PathBuf {
    let first = dir.join(file_name);
    if !first.exists() {
        return first;
    }
    let (stem, extension) = match file_name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => {
            (stem, format!(".{extension}"))
        }
        _ => (file_name, String::new()),
    };
    let mut index: u64 = 1;
    loop {
        let candidate = dir.join(format!("{stem} ({index}){extension}"));
        if !candidate.exists() {
            return candidate;
        }
        index = index.saturating_add(1);
    }
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "tdeeeg-download-test-{}-{}-{}",
            std::process::id(),
            tag,
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("创建测试临时目录");
        dir
    }

    #[test]
    fn file_name_never_escapes_download_directory() {
        let source = std::path::Path::new("fallback.bin");
        assert_eq!(safe_file_name("../../escape.txt", source), "escape.txt");
        assert_eq!(safe_file_name("C:\\temp\\a:b?.png", source), "a_b_.png");
        assert_eq!(safe_file_name("..", source), "fallback.bin");
    }

    #[test]
    fn duplicate_download_names_do_not_overwrite() {
        let dir = temp_dir("duplicate");
        let first = unique_download_path(&dir, "photo.jpg");
        std::fs::write(&first, b"first").expect("写首个文件");
        let second = unique_download_path(&dir, "photo.jpg");
        assert_eq!(
            second.file_name().and_then(|name| name.to_str()),
            Some("photo (1).jpg")
        );
        assert_eq!(std::fs::read(&first).expect("读首个文件"), b"first");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
