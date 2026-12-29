//! layout：窗口壳层。

pub mod backdrop;
pub mod bottom_nav;
pub mod bottom_nav_glass;
pub mod debug_hud;
pub mod frost;
pub mod page_transition;
pub mod shell;
pub mod side_nav;
pub mod splash;
pub mod splash_login;
pub mod theme_reveal;
pub mod title_bar;
pub mod window_corners;

#[cfg(windows)]
pub mod ffmpeg_video;
#[cfg(windows)]
pub mod video_wallpaper;
#[cfg(not(windows))]
#[path = "video_wallpaper_stub.rs"]
pub mod video_wallpaper;
