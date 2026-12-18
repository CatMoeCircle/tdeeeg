//! tdeeeg 原生客户端库：业务 / 数据层 + egui UI 实现。
//!
//! 二进制入口：`src/main.rs` → `tdeeeg`（`cargo run` 直接进 egui 界面）。

// 大的 `json!` 字面量（TDLib fixtures / tests）会超过默认 128 层宏递归上限；
// 这里抬到 256，避免在单测里被迫拆散可读的 JSON 字面量。
#![recursion_limit = "256"]

pub mod accounts;
pub mod ai;
pub mod app;
// 应用前后台生命周期（Android Activity 停止 / 恢复）→ 视频暂停与后台归来通知。
pub mod app_lifecycle;
// Android 系统字体：主字体挑选 + 按字符懒加载回退（只在 Android 注册）。
pub mod android_fonts;
pub mod assets;
pub mod auth;
pub mod data;
pub mod filedlg;
pub mod i18n;
pub mod instance;
#[cfg(feature = "dual-process")]
pub mod ipc;
pub mod miniapp;
// 帧节奏：按显示器刷新率换算「一个显示帧」（egui 0.38 的 monitor_refresh_rate）。
pub mod pacing;
pub mod paint;
pub mod paths;
pub mod phone;
pub mod settings;
pub mod smtc;
pub mod start;
pub mod store;
pub mod system_proxy;
pub mod tdlib;
pub mod theme;
pub mod translate;
pub mod tray;
pub mod ui;
pub mod window;
pub mod window_state;
