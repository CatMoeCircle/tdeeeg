//! tdeeeg egui 原生客户端入口。
//!
//! 纯 Rust：eframe/egui 直接绘制，没有 WebView / Vue / TypeScript / Tauri IPC。
//! 窗口为无边框（decorations=false），标题栏按钮由 egui 自绘。
//!
//! 启动逻辑在 `tdeeeg_lib::start`：那份代码同时被 Android 的 `android_main` 使用，
//! 而 `android_main` 必须由 cdylib 导出（原因见 src/start.rs 顶部注释）。

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() -> eframe::Result<()> {
    tdeeeg_lib::start::run()
}
