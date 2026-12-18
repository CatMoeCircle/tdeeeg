//! 音乐封面外部兜底（内嵌封面缺失时查 iTunes Search）。
//!
//! 数据优先级：
//! 1. TDLib 内嵌的 `album_cover_thumbnail` / `album_cover_minithumbnail`（走 avatar 媒体管线）；
//! 2. 内嵌封面为空时，用 `performer` + `title` 查 iTunes Search；无结果保持无封面。
//!
//! 实现要点：
//! - 后台线程串行 retry（最多 3 次），不阻塞 UI；完成后 `ctx.request_repaint()`；
//! - 结果按 `artist - title`（小写）缓存在进程内，确认无结果也缓存（避免重复打接口）；
//! - 纹理按 key 存进 egui `Context` 的临时数据，切换账号 / 重建 Context 不会拿到旧纹理。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use eframe::egui::{self, Rect, TextureHandle, Ui};

/// 请求失败后多久允许重试（失败不持久化，下次仍可再试；这里避免字面每帧重试）。
const RETRY_AFTER: Duration = Duration::from_secs(60);
const MAX_ATTEMPTS: usize = 3;
const RETRY_DELAY: Duration = Duration::from_millis(400);

enum CoverState {
    Pending,
    Ready {
        image: egui::ColorImage,
        /// 落盘后的封面文件；系统媒体栏（Android MediaSession / Windows SMTC）要的是路径。
        path: Option<PathBuf>,
    },
    /// 接口正常返回但没有 artwork：确认无封面，进程内不再请求。
    Empty,
    /// 网络 / 解析失败：过 RETRY_AFTER 后会重新尝试。
    Failed(Instant),
}

/// 外部封面落盘文件名：条目 key 的稳定 FNV-1a 哈希 + 图片扩展名。
fn artwork_file_name(key: &str, extension: &str) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in key.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}.{extension}")
}

fn artwork_path(key: &str, extension: &str) -> Option<PathBuf> {
    let dir = crate::paths::resolve_data_dir()
        .join("cache")
        .join("music-covers");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join(artwork_file_name(key, extension)))
}

fn image_extension(format: image::ImageFormat) -> &'static str {
    match format {
        image::ImageFormat::Jpeg => "jpg",
        image::ImageFormat::Png => "png",
        image::ImageFormat::WebP => "webp",
        _ => "img",
    }
}

/// 把外部封面原样写进数据目录；系统媒体会话按路径读取，不经过 egui 纹理。
fn save_artwork(key: &str, bytes: &[u8], format: image::ImageFormat) -> Option<PathBuf> {
    let path = artwork_path(key, image_extension(format))?;
    if !path.is_file() {
        std::fs::write(&path, bytes).ok()?;
    }
    Some(path)
}

fn cache() -> &'static Mutex<HashMap<String, CoverState>> {
    static CACHE: OnceLock<Mutex<HashMap<String, CoverState>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 封面查询 key（`term.toLowerCase()`）。
pub fn cover_key(artist: &str, title: &str) -> Option<String> {
    let artist = artist.trim();
    let title = title.trim();
    if artist.is_empty() && title.is_empty() {
        return None;
    }
    let term = match (artist.is_empty(), title.is_empty()) {
        (false, false) => format!("{artist} - {title}"),
        (false, true) => artist.to_owned(),
        (true, false) => title.to_owned(),
        (true, true) => return None,
    };
    Some(term.to_lowercase())
}

/// iTunes Search 请求 URL（款参数：entity=song&limit=4）。
fn search_url(artist: &str, title: &str) -> Option<String> {
    let artist = artist.trim();
    let title = title.trim();
    let term = match (artist.is_empty(), title.is_empty()) {
        (false, false) => format!("{artist} - {title}"),
        (false, true) => artist.to_owned(),
        (true, false) => title.to_owned(),
        (true, true) => return None,
    };
    Some(format!(
        "https://itunes.apple.com/search?term={}&entity=song&limit=4",
        percent_encode(&term)
    ))
}

/// URL 查询参数编码（application/x-www-form-urlencoded 的子集，空格 → %20）。
fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len() * 3);
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// artworkUrl100 → 600x600bb。
fn upgrade_artwork_url(url: &str) -> String {
    let bytes = url.as_bytes();
    let mut index = 0usize;
    while index + 4 < bytes.len() {
        if bytes[index] == b'/' {
            let mut cursor = index + 1;
            while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
                cursor += 1;
            }
            if cursor > index + 1 && bytes.get(cursor) == Some(&b'x') {
                let mut second = cursor + 1;
                while second < bytes.len() && bytes[second].is_ascii_digit() {
                    second += 1;
                }
                if second > cursor + 1 && bytes.get(second..second + 3) == Some(b"bb.") {
                    let mut out = String::with_capacity(url.len() + 2);
                    out.push_str(&url[..index]);
                    out.push_str("/600x600bb.");
                    out.push_str(&url[second + 3..]);
                    return out;
                }
            }
        }
        index += 1;
    }
    url.to_owned()
}

/// 从 iTunes Search 的 JSON 里取第一条结果的封面并升到 600。
fn parse_artwork(json: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let artwork = value
        .pointer("/results/0/artworkUrl100")
        .and_then(serde_json::Value::as_str)?;
    Some(upgrade_artwork_url(artwork))
}

struct FetchedCover {
    image: egui::ColorImage,
    bytes: Vec<u8>,
    format: image::ImageFormat,
}

fn fetch_once(artist: &str, title: &str) -> Result<Option<FetchedCover>, ()> {
    let url = search_url(artist, title).ok_or(())?;
    let response = ureq::get(&url)
        .timeout(Duration::from_secs(10))
        .call()
        .map_err(|_| ())?;
    let body = response.into_string().map_err(|_| ())?;
    let Some(artwork) = parse_artwork(&body) else {
        return Ok(None);
    };
    let response = ureq::get(&artwork)
        .timeout(Duration::from_secs(12))
        .call()
        .map_err(|_| ())?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut response.into_reader(), &mut bytes).map_err(|_| ())?;
    let format = image::guess_format(&bytes).map_err(|_| ())?;
    let image = image::load_from_memory_with_format(&bytes, format).map_err(|_| ())?;
    let rgba = image.to_rgba8();
    Ok(Some(FetchedCover {
        image: egui::ColorImage::from_rgba_unmultiplied(
            [rgba.width() as usize, rgba.height() as usize],
            rgba.as_raw(),
        ),
        bytes,
        format,
    }))
}

fn worker(ctx: Option<egui::Context>, key: String, artist: String, title: String) {
    let mut last_error = false;
    for attempt in 0..MAX_ATTEMPTS {
        match fetch_once(&artist, &title) {
            Ok(Some(fetched)) => {
                let path = save_artwork(&key, &fetched.bytes, fetched.format);
                if let Ok(mut map) = cache().lock() {
                    map.insert(
                        key,
                        CoverState::Ready {
                            image: fetched.image,
                            path,
                        },
                    );
                }
                eprintln!("[music-cover] iTunes 封面命中：{artist} - {title}");
                if let Some(ctx) = ctx.as_ref() {
                    ctx.request_repaint();
                }
                return;
            }
            Ok(None) => {
                if let Ok(mut map) = cache().lock() {
                    map.insert(key, CoverState::Empty);
                }
                eprintln!("[music-cover] iTunes 无结果：{artist} - {title}");
                if let Some(ctx) = ctx.as_ref() {
                    ctx.request_repaint();
                }
                return;
            }
            Err(()) => {
                last_error = true;
                if attempt + 1 < MAX_ATTEMPTS {
                    std::thread::sleep(RETRY_DELAY * (attempt as u32 + 1));
                }
            }
        }
    }
    if last_error {
        if let Ok(mut map) = cache().lock() {
            map.insert(key, CoverState::Failed(Instant::now()));
        }
        eprintln!("[music-cover] iTunes 请求失败：{artist} - {title}");
        if let Some(ctx) = ctx.as_ref() {
            ctx.request_repaint();
        }
    }
}

/// 查询 / 启动外部封面；已就绪时返回纹理。
pub fn external_texture(ctx: &egui::Context, artist: &str, title: &str) -> Option<TextureHandle> {
    let key = cover_key(artist, title)?;
    let id = egui::Id::unique(("music-itunes-cover", key.clone()));
    if let Some(texture) = ctx.data(|data| data.get_temp::<TextureHandle>(id)) {
        return Some(texture);
    }

    let spawn = {
        let mut map = cache().lock().ok()?;
        match map.get(&key) {
            Some(CoverState::Ready { image, .. }) => {
                let image = image.clone();
                drop(map);
                return Some(texture_from_image(ctx, id, &key, image));
            }
            Some(CoverState::Pending) | Some(CoverState::Empty) => return None,
            Some(CoverState::Failed(at)) if at.elapsed() < RETRY_AFTER => return None,
            _ => {
                map.insert(key.clone(), CoverState::Pending);
                true
            }
        }
    };
    if spawn {
        let ctx = Some(ctx.clone());
        let artist = artist.trim().to_owned();
        let title = title.trim().to_owned();
        std::thread::spawn(move || worker(ctx, key, artist, title));
    }
    None
}

/// 系统媒体栏用的外部封面路径：只读取已落盘结果，不发起网络请求。
pub fn cached_artwork_path(artist: &str, title: &str) -> Option<PathBuf> {
    let key = cover_key(artist, title)?;
    let path = {
        let map = cache().lock().ok()?;
        match map.get(&key) {
            Some(CoverState::Ready { path, .. }) => path.clone(),
            _ => None,
        }
    }?;
    path.is_file().then_some(path)
}

/// 在后台补一次外部封面（系统媒体栏需要在 UI 绘制之外也能拿到路径）。
/// 已在请求 / 已确认无结果 / 失败退避期内时直接返回。
pub fn request_external_cover(artist: &str, title: &str) {
    let Some(key) = cover_key(artist, title) else {
        return;
    };
    let spawn = {
        let Ok(mut map) = cache().lock() else {
            return;
        };
        match map.get(&key) {
            Some(CoverState::Pending | CoverState::Empty) => false,
            Some(CoverState::Failed(at)) if at.elapsed() < RETRY_AFTER => false,
            Some(CoverState::Ready { .. }) => false,
            _ => {
                map.insert(key.clone(), CoverState::Pending);
                true
            }
        }
    };
    if spawn {
        let artist = artist.trim().to_owned();
        let title = title.trim().to_owned();
        std::thread::spawn(move || worker(None, key, artist, title));
    }
}

fn texture_from_image(
    ctx: &egui::Context,
    id: egui::Id,
    key: &str,
    image: egui::ColorImage,
) -> TextureHandle {
    let texture = ctx.load_texture(
        format!("music-itunes-cover:{key}"),
        image,
        egui::TextureOptions::LINEAR,
    );
    ctx.data_mut(|data| data.insert_temp(id, texture.clone()));
    texture
}

/// 画外部封面（圆角按 percentage 语义与 paint_music_cover 一致）；未就绪返回 false。
pub fn paint_external(ui: &Ui, rect: Rect, artist: &str, title: &str, radius_pct: u8) -> bool {
    let Some(texture) = external_texture(ui.ctx(), artist, title) else {
        return false;
    };
    let radius = (rect.width().min(rect.height()) * radius_pct as f32 / 200.0).round() as u8;
    egui::Image::new((texture.id(), rect.size()))
        .corner_radius(radius)
        .paint_at(ui, rect);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_key_matches_web_term_format() {
        assert_eq!(
            cover_key("周杰伦", "晴天").as_deref(),
            Some("周杰伦 - 晴天")
        );
        assert_eq!(cover_key("  ", "File.mp3").as_deref(), Some("file.mp3"));
        assert_eq!(cover_key("Artist", "").as_deref(), Some("artist"));
        assert_eq!(cover_key(" ", " "), None);
    }

    #[test]
    fn search_url_percent_encodes_terms() {
        let url = search_url("A B", "C&D").unwrap();
        assert!(url.starts_with("https://itunes.apple.com/search?term="));
        assert!(url.contains("A%20B%20-%20C%26D"));
        assert!(url.ends_with("&entity=song&limit=4"));
    }

    #[test]
    fn artwork_url_is_upgraded_to_600() {
        assert_eq!(
            upgrade_artwork_url("https://is1-ssl.mzstatic.com/image/thumb/x/100x100bb.jpg"),
            "https://is1-ssl.mzstatic.com/image/thumb/x/600x600bb.jpg"
        );
        assert_eq!(
            upgrade_artwork_url("https://example.com/cover.jpg"),
            "https://example.com/cover.jpg"
        );
        assert_eq!(upgrade_artwork_url("100x100bb"), "100x100bb");
    }

    #[test]
    fn artwork_file_name_is_stable_and_keeps_extension() {
        let first = artwork_file_name("周杰伦 - 晴天", "jpg");
        assert_eq!(first, artwork_file_name("周杰伦 - 晴天", "jpg"));
        assert!(first.ends_with(".jpg"));
        assert_eq!(first.len(), 20);
        assert_ne!(first, artwork_file_name("周杰伦 - 晴天", "png"));
        assert_ne!(first, artwork_file_name("周杰伦 - 七里香", "jpg"));
    }

    #[test]
    fn parses_first_itunes_artwork() {
        let json = r#"{"resultCount":1,"results":[{"artworkUrl100":"https://is1-ssl.mzstatic.com/a/100x100bb.jpg"}]}"#;
        assert_eq!(
            parse_artwork(json).as_deref(),
            Some("https://is1-ssl.mzstatic.com/a/600x600bb.jpg")
        );
        assert_eq!(parse_artwork(r#"{"resultCount":0,"results":[]}"#), None);
        assert_eq!(parse_artwork("not json"), None);
    }

    /// 真网络冒烟测试：默认跳过，显式设置 `TD_LIVE_ITUNES=1` 才真正请求
    /// （`TD_LIVE_ITUNES=1 cargo test --lib music_cover::tests::live`）。
    #[test]
    fn live_itunes_fetch_returns_image() {
        if std::env::var("TD_LIVE_ITUNES").ok().as_deref() != Some("1") {
            eprintln!("跳过 live iTunes 冒烟测试：设置 TD_LIVE_ITUNES=1 才跑真网络");
            return;
        }
        let image = fetch_once("Ariana Grande", "Positions").expect("网络请求失败");
        let image = image.expect("iTunes 应返回封面");
        assert!(image.image.resolution()[0] > 100);
    }
}
