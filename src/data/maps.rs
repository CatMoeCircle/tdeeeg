//! 外部地图链接（微软 Bing 地图）：纯字符串拼装，便于单测。
//!
//! 参数口径来自 Microsoft Learn「Create a Custom Map URL」：
//! <https://learn.microsoft.com/bingmaps/articles/create-a-custom-map-url>
//! - `sp=point.<lat>_<lon>_<title>_<notes>_<link>_<photo>`：collections 的 `point` 类目，
//!   **图钉**落在指定坐标；`_` 是字段分隔符（标题里出现 `_` 要双重编码成 `%255F`）；
//! - `cp=<lat>~<lon>&lvl=<1..20>`：把视野直接定在坐标上（只给 `sp` 时由 Bing 自行决定视野）。
//!
//! 坐标是十进制度（WGS84）：TDLib `messageLocation` 的 `location_.latitude/longitude`
//! 同口径，绘制缩略图的 `getMapThumbnailFile` 也吃这组值，点开网页后图钉与缩略图同位。
//!
//! 为什么不用 Windows「地图」应用的 `bingmaps:` 协议（Microsoft Learn「URI scheme for
//! the Windows Maps app」）：那个协议只有 `collection=point.<lat>_<lon>_<name>` 能落图钉、
//! **没有** `sp` 参数；带 `sp=point` 的是 Bing 地图网页地址，这里统一用它（交给系统
//! 浏览器打开，Windows / Linux / macOS 行为一致）。

/// 地图默认缩放级别（消息里的静态地图缩略图同一口径： 固定 16）。
const MAP_LEVEL: u8 = 16;

/// 微软 Bing 地图打开链接：`sp=point` 在指定坐标落图钉（可选标题）。
///
/// 标题为空时用零宽空格占位：Bing 对 `sp=point.<lat>_<lon>` / 末尾空标题
/// 都会拿坐标当图钉名称；只有给一个不可见标题，详细信息卡才不再显示经纬度。
pub fn bing_maps_url(latitude: f64, longitude: f64, title: &str) -> String {
    let lat = format_coord(latitude);
    let lon = format_coord(longitude);
    let mut url = format!("https://www.bing.com/maps?sp=point.{lat}_{lon}_");
    let title = encode_title(title);
    url.push_str(if title.is_empty() {
        "%E2%80%8B"
    } else {
        &title
    });
    url.push_str(&format!("&cp={lat}~{lon}&lvl={MAP_LEVEL}"));
    url
}

/// 坐标：固定 6 位小数（约 0.1m 精度）；非有限值按 0 处理，避免拼出 `NaN`。
fn format_coord(value: f64) -> String {
    if value.is_finite() {
        format!("{value:.6}")
    } else {
        "0.000000".to_owned()
    }
}

/// 标题编码：`sp` 里 `_` 是字段分隔符，按文档要求双重编码成 `%255F`；
/// 其余非安全字符（空白、`&`、中文等）一律按 UTF-8 百分号编码。
fn encode_title(title: &str) -> String {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(trimmed.len() * 3);
    for byte in trimmed.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' => out.push(byte as char),
            b'_' => out.push_str("%255F"),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_is_placed_with_sp_point() {
        let url = bing_maps_url(39.9042, 116.4074, "天安门");
        assert!(url.starts_with("https://www.bing.com/maps?sp=point.39.904200_116.407400_"));
        // 中文按 UTF-8 百分号编码
        assert!(url.contains("%E5%A4%A9%E5%AE%89%E9%97%A8"));
        // 视野也定在同一个坐标
        assert!(url.ends_with("&cp=39.904200~116.407400&lvl=16"));
    }

    #[test]
    fn title_separators_are_escaped() {
        let url = bing_maps_url(1.5, -2.5, "A_B & C");
        assert!(url.contains("A%255FB%20%26%20C"));
    }

    #[test]
    fn empty_title_keeps_separator_to_avoid_coordinate_label() {
        let url = bing_maps_url(1.0, 2.0, "   ");
        assert!(
            url.starts_with("https://www.bing.com/maps?sp=point.1.000000_2.000000_%E2%80%8B&cp=")
        );
    }

    #[test]
    fn invalid_coordinates_fall_back_to_zero() {
        let url = bing_maps_url(f64::NAN, f64::INFINITY, "");
        assert!(url.contains("sp=point.0.000000_0.000000"));
    }
}
