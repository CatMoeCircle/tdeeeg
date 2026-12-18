//! 非 Windows 平台的视频壁纸占位实现。
//!
//! 视频壁纸只有 Windows 后端（Media Foundation 主路径 + 进程内 FFmpeg 兜底）。
//! 非 Windows 构建里 `backdrop::video_texture` 直接返回 None（见
//! src/ui/layout/backdrop.rs 的 `#[cfg(not(windows))]` 版本），选中的视频壁纸会
//! 自动退回图片或纯色，所以这个模块不需要再导出任何类型。
