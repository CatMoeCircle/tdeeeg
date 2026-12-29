//! 外观设置扩展状态（消息气泡/字体/贴纸/聊天列表/主题样式/壁纸模糊）。
//!
//! 本文件由对应设置页子模块独占维护：页面需要的新选项状态都加在这里，
//! 不要改 `src/settings/mod.rs`（那边只挂一个字段）。
//!
//! 默认值约定：里默认值不是 0
//! 数值项用 `Option<T>` 存，`None` = 「沿用 默认值」（derive(Default) 只能给 0
//! 而 默认是 12px / 14px / 100% / 85% / 160px 等，用 None 表达默认态
//! 页面读取时 `unwrap_or` 回落到下面的常量）。

use crate::paint::Rgb;

// ── 默认值──
/// 消息气泡圆角默认 12px
pub const DEFAULT_MESSAGE_CORNER_RADIUS: u8 = 12;
/// 消息字体大小默认 14px
pub const DEFAULT_MESSAGE_FONT_SIZE: u8 = 14;
/// 消息整体缩放默认 100%
pub const DEFAULT_MESSAGE_SCALE_PCT: u8 = 100;
/// 媒体尺寸系数默认 85%
pub const DEFAULT_MEDIA_SCALE_PCT: u8 = 85;
/// 贴纸大小默认 160px
pub const DEFAULT_STICKER_SIZE: u32 = 160;

/// 分组栏未读计数模式（chatList.unreadCountMode，默认会话数）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum UnreadCountMode {
    /// 未读对话数量（默认 chats）
    #[default]
    Chats,
    /// 未读消息总数（messages）
    Messages,
}

/// 视频播放器控制条样式（外观页「视频播放器样式」）。
///
/// - `Classic`：悬浮圆角控制卡（播放/进度/音量/倍速/画质/全屏）。
/// - `Immersive`：贴底整条控制栏，右侧带音轨 / 字幕轨 / 画质 / 画面缩放按钮；
///   音轨与字幕轨只在文件本身含多余轨道（如部分 MKV）时出现。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum VideoPlayerStyle {
    /// 经典：悬浮圆角控制卡（默认）
    #[default]
    Classic,
    /// 沉浸：贴底整条控制栏
    Immersive,
}

impl VideoPlayerStyle {
    /// 全部候选（外观页卡片顺序）。
    pub fn all() -> &'static [VideoPlayerStyle] {
        &[Self::Classic, Self::Immersive]
    }

    /// 卡片标题 / 预览卡副标题。
    pub fn label(self) -> &'static str {
        match self {
            Self::Classic => "ThemeClassic",
            Self::Immersive => "own.legacy.immersive",
        }
    }

    /// 当前语言下的标题（渲染处用这个，`label()` 只留作中文兜底）。
    ///
    /// `Classic` 用语言包 `ThemeClassic`；`Immersive` 与说明文案没有语言包条目，走 own.json 自有文案。
    pub fn label_text(self) -> String {
        match self {
            Self::Classic => crate::i18n::tr("ThemeClassic", "ThemeClassic"),
            Self::Immersive => crate::i18n::tr_owned(self.label()),
        }
    }

    /// 当前语言下的卡片说明。
    pub fn description_text(self) -> String {
        crate::i18n::tr_owned(self.description())
    }

    /// 当前语言下的完整名称（设置主页 / 预览卡标题）。
    pub fn detail_text(self) -> String {
        crate::i18n::tr_owned(self.detail())
    }

    /// 卡片说明。
    pub fn description(self) -> &'static str {
        match self {
            Self::Classic => "",
            Self::Immersive => "own.settings-misc.audio_subtitles_quality",
        }
    }

    /// 设置主页 / 预览卡里展示的完整名称。
    pub fn detail(self) -> &'static str {
        match self {
            Self::Classic => "own.legacy.classic_default",
            Self::Immersive => "own.legacy.immersive",
        }
    }
}

/// 语义色行内调色板当前展开的行（None = 全部收起）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum SemanticSlot {
    #[default]
    None,
    Success,
    Warning,
    Error,
}

/// 外观设置扩展状态（消息气泡/字体/贴纸/聊天列表/主题样式/壁纸模糊）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AppearanceExtra {
    // ── 界面材质 ─────────────────────────────────────────────
    /// 手机底栏液态玻璃效果（默认开启，可在外观设置中关闭）
    pub liquid_glass: bool,

    // ── 聊天页面 · 消息气泡 / 字体 / 缩放 ───────────────────
    /// 消息气泡圆角 0..=24px；None = 默认 12px
    pub message_corner_radius: Option<u8>,
    /// 4 角对称（默认 false：入站左侧 / 出站右侧按分组与尾部收小圆角）
    pub message_corner_symmetrical: bool,
    /// 字体大小 11..=20px；None = 默认 14px
    pub message_font_size: Option<u8>,
    /// 消息整体缩放 80..=120%；None = 默认 100%
    pub message_scale_pct: Option<u8>,
    /// 媒体尺寸系数 60..=120%；None = 默认 85%
    pub media_scale_pct: Option<u8>,
    /// 点击机器人命令时添加到输入框而非直接发送（默认 false）
    pub bot_command_insert: bool,
    // ── 聊天页面 · 贴纸 / 表情面板 ─────────────────────────
    /// 贴纸大小 96..=320px（步进 4）；None = 默认 160px
    pub sticker_size: Option<u32>,

    // ── 分组文件夹样式补充 ─────────────────────────────────
    /// 对话列表滚到顶/底再继续滚动时切换分组（默认 false）
    pub scroll_switch_folder: bool,

    // ── 聊天列表补充 ───────────────────────────────────────
    /// 话题模式头像跟随头像圆角（默认 false）
    pub forum_avatar_follows_radius: bool,
    /// 话题标签栏位置：0 = 左侧图标栏、1 = 顶部胶囊、2 = 底部胶囊
    /// （settings.topicTagBar.position，默认左侧）。
    pub topic_tag_position: u8,
    /// 未读角标显示在消息预览左侧（默认 false）
    pub badge_on_left: bool,
    /// 左侧未读角标仅对静音会话生效（默认 false）
    pub badge_on_left_muted_only: bool,
    /// 分组栏未读计数模式（会话数 / 消息数，默认会话数）
    pub unread_count_mode: UnreadCountMode,

    // ── 主题补充：语义色 / 圆角 / 阴影 / 密度 ──────────────
    /// 成功色；None = theme::success()
    #[serde(default, with = "crate::settings::persist::color_opt")]
    pub success_color: Option<Rgb>,
    /// 警告色；None = theme::warning()
    #[serde(default, with = "crate::settings::persist::color_opt")]
    pub warning_color: Option<Rgb>,
    /// 危险色；None = theme::error()
    #[serde(default, with = "crate::settings::persist::color_opt")]
    pub error_color: Option<Rgb>,
    /// 当前展开行内调色板的语义色行（仅界面状态，不持久化）
    #[serde(skip)]
    pub semantic_slot: SemanticSlot,

    // ── 对话壁纸补充 ───────────────────────────────────────
    /// 图片壁纸模糊 0..=24px（默认 0）
    pub wallpaper_blur: u8,
    /// 深色模式下使用深色壁纸（默认 false）
    pub wallpaper_dark_mode: bool,
    /// 已保存的本地壁纸绝对路径（图片或视频）
    pub saved_wallpapers: Vec<String>,
    /// 已选中的本地壁纸下标
    pub saved_wallpaper_selected: Option<usize>,

    // ── 视频播放器 ─────────────────────────────────────────
    /// 视频查看器控制条样式（默认经典悬浮卡）
    pub video_player_style: VideoPlayerStyle,
}

impl Default for AppearanceExtra {
    fn default() -> Self {
        Self {
            liquid_glass: true,
            message_corner_radius: None,
            message_corner_symmetrical: false,
            message_font_size: None,
            message_scale_pct: None,
            media_scale_pct: None,
            bot_command_insert: false,
            sticker_size: None,
            scroll_switch_folder: false,
            forum_avatar_follows_radius: false,
            topic_tag_position: 0,
            badge_on_left: false,
            badge_on_left_muted_only: false,
            unread_count_mode: UnreadCountMode::Chats,
            success_color: None,
            warning_color: None,
            error_color: None,
            semantic_slot: SemanticSlot::None,
            wallpaper_blur: 0,
            wallpaper_dark_mode: false,
            saved_wallpapers: Vec::new(),
            saved_wallpaper_selected: None,
            video_player_style: VideoPlayerStyle::Classic,
        }
    }
}

impl AppearanceExtra {
    /// 消息气泡圆角（含 默认值 12px）。
    pub fn message_corner_radius(&self) -> u8 {
        self.message_corner_radius
            .unwrap_or(DEFAULT_MESSAGE_CORNER_RADIUS)
            .min(24)
    }

    /// 消息字体大小（含 默认值 14px）。
    pub fn message_font_size(&self) -> u8 {
        self.message_font_size
            .unwrap_or(DEFAULT_MESSAGE_FONT_SIZE)
            .clamp(11, 20)
    }

    /// 消息整体缩放百分比（含 默认值 100%）。
    pub fn message_scale_pct(&self) -> u8 {
        self.message_scale_pct
            .unwrap_or(DEFAULT_MESSAGE_SCALE_PCT)
            .clamp(80, 120)
    }

    /// 媒体尺寸系数百分比（含 默认值 85%）。
    pub fn media_scale_pct(&self) -> u8 {
        self.media_scale_pct
            .unwrap_or(DEFAULT_MEDIA_SCALE_PCT)
            .clamp(60, 120)
    }

    /// 贴纸大小（含 默认值 160px）。
    pub fn sticker_size(&self) -> u32 {
        self.sticker_size
            .unwrap_or(DEFAULT_STICKER_SIZE)
            .clamp(96, 320)
    }

    /// 成功色（留空回落 theme::success()）。
    pub fn success_color(&self) -> Rgb {
        self.success_color.unwrap_or(crate::theme::SUCCESS_RGB)
    }

    /// 警告色（留空回落 theme::warning()）。
    pub fn warning_color(&self) -> Rgb {
        self.warning_color.unwrap_or(crate::theme::WARNING_RGB)
    }

    /// 危险色（留空回落 theme::error()）。
    pub fn error_color(&self) -> Rgb {
        self.error_color.unwrap_or(crate::theme::ERROR_RGB)
    }

    /// 清理已写入的 mock 名称，并去重本地资源路径。
    pub fn sanitize_local_resources(&mut self) -> bool {
        let before_wallpapers = self.saved_wallpapers.clone();
        let before_selected = self.saved_wallpaper_selected;

        let mut paths = Vec::with_capacity(self.saved_wallpapers.len());
        for path in self.saved_wallpapers.drain(..) {
            if std::path::Path::new(&path).is_absolute() && !paths.contains(&path) {
                paths.push(path);
            }
        }
        self.saved_wallpapers = paths;
        if self
            .saved_wallpaper_selected
            .is_some_and(|index| index >= self.saved_wallpapers.len())
        {
            self.saved_wallpaper_selected = None;
        }

        before_wallpapers != self.saved_wallpapers
            || before_selected != self.saved_wallpaper_selected
    }
}

#[cfg(test)]
mod tests {
    use super::AppearanceExtra;

    #[test]
    fn liquid_glass_defaults_on() {
        assert!(AppearanceExtra::default().liquid_glass);
    }

    #[test]
    fn liquid_glass_old_settings_fallback_on() {
        let extra: AppearanceExtra = serde_json::from_str("{}").expect("default extra");
        assert!(extra.liquid_glass);
    }

    #[test]
    fn liquid_glass_explicit_off_persists() {
        let json = serde_json::to_string(&AppearanceExtra {
            liquid_glass: false,
            ..AppearanceExtra::default()
        })
        .expect("serialize extra");
        let extra: AppearanceExtra = serde_json::from_str(&json).expect("deserialize extra");
        assert!(!extra.liquid_glass);
    }
}
