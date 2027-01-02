//! Small framework-independent application helpers.

use super::*;

/// TDLib `file` 对象 → 头像贴图管线（updateFile / file 回复共用）。
///
/// 只接受**下载完成**的文件：下载中的 `local.path` 也可能非空，交给解码器会把
/// 半张 JPEG 解成灰边图，而且 RGBA 缓存后不会再刷新（就是「图片加载一半」）。
pub(crate) fn note_avatar_file(file: &Value) {
    if let Some((file_id, path)) = avatar_file_path(file) {
        if std::env::var_os("TD_TRACE").is_some() {
            eprintln!("[avatar] file ready {file_id}");
        }
        let unique_id = file
            .pointer("/remote/unique_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        crate::ui::components::avatars::note_file_with_id(file_id, unique_id, path);
        return;
    }
    let file_id = file.get("id").and_then(Value::as_i64).unwrap_or(0) as i32;
    if file_id != 0 && avatar_file_removed_legacy(file) {
        // 存储优化删了本地缓存：让头像缓存作废旧落盘路径，重新排队下载。
        forget_avatar_file(file_id);
    }
}

/// 有效头像文件：file_id 非 0、整份文件下载完成、local.path 非空。
fn avatar_file_path(file: &Value) -> Option<(i32, &std::path::Path)> {
    let file_id = file.get("id").and_then(Value::as_i64).unwrap_or(0) as i32;
    if file_id == 0 || !crate::store::models::file_downloaded(file) {
        return None;
    }
    let path = file
        .pointer("/local/path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())?;
    Some((file_id, std::path::Path::new(path)))
}

/// 本地完整文件已被 TDLib 清掉（存储优化删缓存 / 文件被清理）。
fn avatar_file_removed_legacy(file: &Value) -> bool {
    let Some(local) = file.get("local") else {
        return false;
    };
    let path = local
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let completed = local
        .get("is_downloading_completed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let active = local
        .get("is_downloading_active")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    path.is_empty() && !completed && !active
}

/// 通知头像管线：某个 file_id 的本地完整文件已不存在。
fn forget_avatar_file(file_id: i32) {
    if std::env::var_os("TD_TRACE").is_some() {
        eprintln!("[avatar] file removed locally {file_id}");
    }
    crate::ui::components::avatars::forget_file(file_id);
}

pub(crate) fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

/// 复制文本到剪贴板，并弹出复制成功的 toast（V3：动作必须有可见结果）。
///
/// App 侧改剪贴板的入口（消息右键「复制文本」、资料信息行右键复制、编辑页成员 /
/// 邀请链接菜单复制、发送者卡片点击复制）统一走这里，成功提示只有一处出处，
/// 也不会和已经自带 toast 的调用方重复弹两条。
pub(crate) fn copy_text_feedback(ctx: &egui::Context, text: impl Into<String>) {
    ctx.copy_text(text.into());
    crate::ui::components::toast::success(crate::i18n::tr("TextCopied", "已复制文本到剪贴板"));
}
