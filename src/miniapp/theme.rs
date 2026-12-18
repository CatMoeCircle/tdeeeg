//! Mini App 主题参数：TDLib themeParameters（整数）与 WebApp SDK themeParams（#rrggbb）。
//!
//! Mini App 通过 TDLib openWebApp / getMainWebApp / getWebAppLinkUrl 的
//! parameters.theme 拿到宿主配色；运行期 app 还会发 web_app_request_theme，
//! 宿主用同一份参数回 theme_changed。
//! 纯 Rust 调色板，不读 DOM；颜色值按 CSS 变量 → 0xRRGGBB 映射，便于单测。
//!
//! 注意：TDLib 主题字段是 0xRRGGBB 整数（不是 ARGB），所以不能直接塞
//! egui 的 Color32；转换在 ThemePalette::from_rgb 里显式做。
//!
//! 两种形状不能混用：`to_theme_parameters()`（TDLib 对象，0xRRGGBB 整数）只发给
//! openWebApp / getMainWebApp 的 parameters.theme；`to_web_app_theme_params()`
//! （snake_case 键 + "#rrggbb" 字符串）才是页面 theme_changed 要的 WebApp SDK 形状；
//! `from_current()` 从客户端当前主题（窗口 / 卡片 / 分隔线 / 品牌色）取值。

use serde_json::{json, Value};

/// Mini App 主题调色板（RGB，0xRRGGBB）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemePalette {
    pub background: u32,
    pub secondary_background: u32,
    pub header_background: u32,
    pub bottom_bar_background: u32,
    pub section_background: u32,
    pub section_separator: u32,
    pub text: u32,
    pub accent_text: u32,
    pub section_header_text: u32,
    pub subtitle_text: u32,
    pub destructive_text: u32,
    pub hint: u32,
    pub link: u32,
    pub button: u32,
    pub button_text: u32,
}

impl ThemePalette {
    /// 浅色（--app-* 浅色变量）。
    pub const fn light() -> Self {
        Self {
            background: 0xf5f5f5,
            secondary_background: 0xeaeaea,
            header_background: 0xf5f5f5,
            bottom_bar_background: 0xf5f5f5,
            section_background: 0xffffff,
            section_separator: 0xeaeaea,
            text: 0x000000,
            accent_text: 0x2aabee,
            section_header_text: 0x666666,
            subtitle_text: 0x666666,
            destructive_text: 0xd54941,
            hint: 0x999999,
            link: 0x2aabee,
            button: 0x2aabee,
            button_text: 0xffffff,
        }
    }

    /// 深色（--app-* 深色变量）。
    pub const fn dark() -> Self {
        Self {
            background: 0x1e293b,
            secondary_background: 0x16202f,
            header_background: 0x26324a,
            bottom_bar_background: 0x26324a,
            section_background: 0x1e293b,
            section_separator: 0x16202f,
            text: 0xffffff,
            accent_text: 0x2aabee,
            section_header_text: 0xb3b3b3,
            subtitle_text: 0xb3b3b3,
            destructive_text: 0xd54941,
            hint: 0x8a8a8a,
            link: 0x2aabee,
            button: 0x2aabee,
            button_text: 0xffffff,
        }
    }

    pub const fn for_dark(dark: bool) -> Self {
        if dark {
            Self::dark()
        } else {
            Self::light()
        }
    }

    /// egui Color32 → 0xRRGGBB。
    pub fn from_rgb(r: u8, g: u8, b: u8) -> u32 {
        ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
    }

    /// TDLib themeParameters JSON（openWebApp 等请求的 parameters.theme）。
    pub fn to_theme_parameters(self) -> Value {
        json!({
            "@type": "themeParameters",
            "background_color": self.background,
            "secondary_background_color": self.secondary_background,
            "header_background_color": self.header_background,
            "bottom_bar_background_color": self.bottom_bar_background,
            "section_background_color": self.section_background,
            "section_separator_color": self.section_separator,
            "text_color": self.text,
            "accent_text_color": self.accent_text,
            "section_header_text_color": self.section_header_text,
            "subtitle_text_color": self.subtitle_text,
            "destructive_text_color": self.destructive_text,
            "hint_color": self.hint,
            "link_color": self.link,
            "button_color": self.button,
            "button_text_color": self.button_text,
        })
    }

    /// 0xRRGGBB → WebApp 规范里的 "#rrggbb"。
    pub fn hex_color(rgb: u32) -> String {
        format!("#{:06x}", rgb & 0x00ff_ffff)
    }

    /// WebApp SDK的 themeParams：**键名 snake_case、值 "#rrggbb"**。
    ///
    /// 这是 theme_changed 事件 theme_params 字段的正确形状，与 TDLib
    /// getThemeParametersJsonString 的输出一致。注意它和 to_theme_parameters()（TDLib
    /// themeParameters 对象：@type + 0xRRGGBB 整数）不是一回事：把后者直接塞给页面，
    /// SDK 读到的 bg_color 会是 undefined，主题参数等于没传。
    pub fn to_web_app_theme_params(self) -> Value {
        json!({
            "bg_color": Self::hex_color(self.background),
            "secondary_bg_color": Self::hex_color(self.secondary_background),
            "header_bg_color": Self::hex_color(self.header_background),
            "bottom_bar_bg_color": Self::hex_color(self.bottom_bar_background),
            "section_bg_color": Self::hex_color(self.section_background),
            "section_separator_color": Self::hex_color(self.section_separator),
            "text_color": Self::hex_color(self.text),
            "accent_text_color": Self::hex_color(self.accent_text),
            "section_header_text_color": Self::hex_color(self.section_header_text),
            "subtitle_text_color": Self::hex_color(self.subtitle_text),
            "destructive_text_color": Self::hex_color(self.destructive_text),
            "hint_color": Self::hex_color(self.hint),
            "link_color": Self::hex_color(self.link),
            "button_color": Self::hex_color(self.button),
            "button_text_color": Self::hex_color(self.button_text),
        })
    }

    /// 按客户端当前主题（crate::theme）生成调色板：Mini App 拿到的必须是**真实**配色，
    /// 而不是写死的一套。
    pub fn from_current() -> Self {
        fn rgb(color: eframe::egui::Color32) -> u32 {
            let [r, g, b, _] = color.to_srgba_unmultiplied();
            ThemePalette::from_rgb(r, g, b)
        }
        let background = crate::theme::window_bg();
        let brand = crate::theme::brand();
        Self {
            background: rgb(background),
            secondary_background: rgb(crate::theme::sidebar_bg()),
            header_background: rgb(background),
            bottom_bar_background: rgb(background),
            section_background: rgb(crate::theme::card_bg()),
            section_separator: rgb(crate::theme::divider()),
            text: rgb(crate::theme::text_primary()),
            accent_text: rgb(brand),
            section_header_text: rgb(crate::theme::text_muted()),
            subtitle_text: rgb(crate::theme::text_muted()),
            destructive_text: rgb(crate::theme::error()),
            hint: rgb(crate::theme::text_faint()),
            link: rgb(brand),
            button: rgb(brand),
            button_text: rgb(crate::theme::on_brand()),
        }
    }

    /// webAppOpenParameters（桌面端使用 fullsize）。
    pub fn open_parameters(self, application_name: &str) -> Value {
        json!({
            "@type": "webAppOpenParameters",
            "theme": self.to_theme_parameters(),
            "application_name": application_name,
            "mode": { "@type": "webAppOpenModeFullSize" },
        })
    }

    /// 按 color_key 取调色板颜色（TDLib web_app_set_header_color 规范）。
    pub fn color_by_key(self, key: &str) -> Option<u32> {
        match key {
            "bg_color" => Some(self.background),
            "secondary_bg_color" => Some(self.secondary_background),
            "bottom_bar_bg_color" => Some(self.bottom_bar_background),
            "section_bg_color" => Some(self.section_background),
            "section_separator_color" => Some(self.section_separator),
            "header_bg_color" => Some(self.header_background),
            _ => None,
        }
    }

    /// 标题栏文字色
    pub fn contrast_on(background: u32) -> u32 {
        let r = ((background >> 16) & 0xff) as f64;
        let g = ((background >> 8) & 0xff) as f64;
        let b = (background & 0xff) as f64;
        if 0.299 * r + 0.587 * g + 0.114 * b > 140.0 {
            0x000000
        } else {
            0xffffff
        }
    }
}

/// #RGB / #RRGGBB → 0xRRGGBB；其它返回 None。
pub fn parse_hex_color(raw: &str) -> Option<u32> {
    let h = raw.trim().trim_start_matches('#');
    match h.len() {
        3 => {
            let v = u32::from_str_radix(h, 16).ok()?;
            let r = ((v >> 8) & 0xf) * 0x11;
            let g = ((v >> 4) & 0xf) * 0x11;
            let b = (v & 0xf) * 0x11;
            Some((r << 16) | (g << 8) | b)
        }
        6 => u32::from_str_radix(h, 16).ok(),
        _ => None,
    }
}

/// 解析 web_app_set_header_color / web_app_set_background_color 事件：
/// { "color": "#RRGGBB" } 或 { "color_key": "bg_color" }。
pub fn parse_color_event(data: &Value, palette: ThemePalette) -> Option<u32> {
    if let Some(raw) = data.get("color").and_then(Value::as_str) {
        return parse_hex_color(raw);
    }
    let key = data.get("color_key").and_then(Value::as_str)?;
    palette.color_by_key(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_color_parsing() {
        assert_eq!(parse_hex_color("#3390ec"), Some(0x3390ec));
        assert_eq!(parse_hex_color("3390ec"), Some(0x3390ec));
        assert_eq!(parse_hex_color("#fff"), Some(0xffffff));
        assert_eq!(parse_hex_color("#000"), Some(0x000000));
        assert_eq!(parse_hex_color("#12345"), None);
        assert_eq!(parse_hex_color(""), None);
        assert_eq!(parse_hex_color("#gggggg"), None);
        assert_eq!(parse_hex_color("  #2aabee  "), Some(0x2aabee));
    }

    #[test]
    fn theme_parameters_shape_matches_tdlib() {
        let dark = ThemePalette::dark().to_theme_parameters();
        assert_eq!(dark["@type"], "themeParameters");
        assert_eq!(dark["background_color"], 0x1e293b);
        assert_eq!(dark["secondary_background_color"], 0x16202f);
        assert_eq!(dark["text_color"], 0xffffff);
        // 0xRRGGBB 必须落在 u32 的 24 位范围内，不能是 ARGB。
        for (key, value) in dark.as_object().unwrap() {
            if key == "@type" {
                continue;
            }
            let v = value.as_u64().unwrap_or_else(|| panic!("{key} 必须是整数"));
            assert!(v <= 0x00ff_ffff, "{key}=0x{v:06x} 超出 0xRRGGBB");
        }
        let light = ThemePalette::light().to_theme_parameters();
        assert_eq!(light["section_background_color"], 0xffffff);
        assert_eq!(light["text_color"], 0);
    }

    #[test]
    fn open_parameters_are_fullsize() {
        let params = ThemePalette::light().open_parameters("tdeeeg");
        assert_eq!(params["@type"], "webAppOpenParameters");
        assert_eq!(params["application_name"], "tdeeeg");
        assert_eq!(params["mode"]["@type"], "webAppOpenModeFullSize");
        assert_eq!(params["theme"]["@type"], "themeParameters");
    }

    #[test]
    fn color_events_resolve_hex_and_keys() {
        let palette = ThemePalette::dark();
        let hex = json!({ "color": "#3390ec" });
        assert_eq!(parse_color_event(&hex, palette), Some(0x3390ec));
        let key = json!({ "color_key": "bg_color" });
        assert_eq!(parse_color_event(&key, palette), Some(0x1e293b));
        let unknown_key = json!({ "color_key": "nope" });
        assert_eq!(parse_color_event(&unknown_key, palette), None);
        let bad_hex = json!({ "color": "#xyz" });
        assert_eq!(parse_color_event(&bad_hex, palette), None);
        assert_eq!(parse_color_event(&json!({}), palette), None);
    }

    #[test]
    fn contrast_picks_readable_titlebar_text() {
        assert_eq!(ThemePalette::contrast_on(0xffffff), 0x000000);
        assert_eq!(ThemePalette::contrast_on(0x000000), 0xffffff);
        assert_eq!(ThemePalette::contrast_on(0x1e293b), 0xffffff);
        assert_eq!(ThemePalette::contrast_on(0xf5f5f5), 0x000000);
    }

    #[test]
    fn from_rgb_strips_alpha() {
        assert_eq!(ThemePalette::from_rgb(0x33, 0x90, 0xec), 0x3390ec);
    }

    #[test]
    fn web_app_theme_params_are_sdk_shaped() {
        let params = ThemePalette::dark().to_web_app_theme_params();
        // 值必须是 #rrggbb 字符串，键名必须是 WebApp SDK 的 snake_case。
        assert_eq!(params["bg_color"], "#1e293b");
        assert_eq!(params["text_color"], "#ffffff");
        assert_eq!(params["button_color"], "#2aabee");
        assert!(params.get("@type").is_none());
        assert!(params.get("background_color").is_none());
        for key in [
            "bg_color",
            "secondary_bg_color",
            "header_bg_color",
            "bottom_bar_bg_color",
            "section_bg_color",
            "section_separator_color",
            "text_color",
            "accent_text_color",
            "section_header_text_color",
            "subtitle_text_color",
            "destructive_text_color",
            "hint_color",
            "link_color",
            "button_color",
            "button_text_color",
        ] {
            let value = params[key]
                .as_str()
                .unwrap_or_else(|| panic!("{key} 必须是字符串"));
            assert_eq!(value.len(), 7, "{key}={value} 必须是 #rrggbb");
            assert!(value.starts_with('#'), "{key}={value} 必须以 # 开头");
        }
    }

    #[test]
    fn hex_color_is_rrggbb() {
        assert_eq!(ThemePalette::hex_color(0x2aabee), "#2aabee");
        assert_eq!(ThemePalette::hex_color(0x000000), "#000000");
        assert_eq!(ThemePalette::hex_color(0xffffff), "#ffffff");
    }
}
