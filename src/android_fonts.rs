//! Android 系统字体：启动只挑一个中文字体，其余字体按「缺什么字符」逐个懒加载。
//!
//! 背景：
//! - `fontdb` 在 Android 上不认识系统字体目录；把整个 `/system/fonts` 扫一遍
//!   喂给 fontdb 才挑到中文主字体。
//! - `egui_system_font_provider` 的 Android 后端（fontique）依赖 `/system/etc/fonts.xml`；
//!   新 ROM（如 HyperOS / Android 17）里该文件已经是一个指向 WebView 主题目录的软链接，
//!   且 generic family 的名字对不上（系统只有 MiSans，没有 Roboto/Noto Sans），
//!   于是 provider 对任何缺字都返回 `None`，正文里的符号 / 生僻字全部落成 `.notdef` 方框。
//!
//! 这里按需回退：
//! 1. 启动时只 mmap 候选字体文件、解析表目录与 `name` 表，选出一个中文字体面；
//! 2. 不把全部字体装进 `FontDefinitions` / epaint：只有主字体链里**真的缺某个字符**时，
//!    epaint 才会调本模块的 [`LazyFontProvider::font_for`]；
//! 3. `font_for` 按候选顺序一次 mmap 一个字体文件，用 `ttf-parser` 检查 cmap 里是否
//!    有这个字符的字形，命中才把该字体面交给 epaint；没命中的映射立即释放；
//! 4. 字体字节不复制进堆：`FontData::from_blob(Arc<Mmap>, index)` 直接共享文件映射，
//!    物理内存由内核按页懒加载。缓存只保留「字符 → 字体面」和真正被用到的字体面，
//!    且 `file → face` 的目录列表本身也是第一次缺字时才扫描。
//!
//! 本模块在非 Android 平台也会编译（只用标准库 + memmap2 + ttf-parser），
//! 方便在桌面跑单测；运行时只有 Android 会注册这个 provider。

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use eframe::egui::{
    FallbackRequest, FontData, FontFamily, FontInsert, FontProvider, FontPriority,
    InsertFontFamily,
};
use memmap2::Mmap;
use ttf_parser::{Face, GlyphId};

/// Android 系统字体候选目录（存在才扫描）。
///
/// `/system/fonts`、`/product/fonts` 是 AOSP / 多数 OEM 的主目录；
/// `/system_ext/fonts`、`/vendor/fonts`、`/odm/fonts` 覆盖部分定制 ROM。
const SYSTEM_FONT_DIRS: &[&str] = &[
    "/system/fonts",
    "/product/fonts",
    "/system_ext/fonts",
    "/system/font_ext",
    "/product/font_ext",
    "/vendor/fonts",
    "/odm/fonts",
];

const FONT_EXTENSIONS: &[&str] = &["ttf", "otf", "ttc", "otc"];

/// 递归扫描的最大深度，避免异常 ROM 目录结构把启动拖慢。
const MAX_SCAN_DEPTH: usize = 3;

/// 单个 `.ttc` 最多检查的面数，防御异常集合文件。
const MAX_FACES_PER_FILE: u32 = 64;

/// 启动时选中的中文主字体面；回退扫描时可以跳过它（它已经整条字体链都在用，
/// 缺字说明它没有该字形）。
static PRIMARY_FACE: OnceLock<FaceKey> = OnceLock::new();

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct FaceKey {
    path: PathBuf,
    index: u32,
}

struct OutlineProbe;

impl ttf_parser::OutlineBuilder for OutlineProbe {
    fn move_to(&mut self, _x: f32, _y: f32) {}
    fn line_to(&mut self, _x: f32, _y: f32) {}
    fn quad_to(&mut self, _x1: f32, _y1: f32, _x: f32, _y: f32) {}
    fn curve_to(&mut self, _x1: f32, _y1: f32, _x2: f32, _y2: f32, _x: f32, _y: f32) {}
    fn close(&mut self) {}
}

/// 字体面是否真的有 `c` 的可渲染字形。
///
/// 只看 `glyph_index` 还不够：部分字体的 cmap 会把字符映射到空字形 / 位图字形。
/// epaint 0.38 支持轮廓、COLR、SVG 与 CBDT/sbix 位图（`color_fonts` 已由
/// `egui_system_font_provider` 的依赖打开），这里按同样口径接受这几种可渲染形式。
fn glyph_supported(face: &Face<'_>, c: char) -> bool {
    let Some(gid) = face.glyph_index(c) else {
        return false;
    };
    if gid == GlyphId(0) {
        return false;
    }
    let mut probe = OutlineProbe;
    if face.outline_glyph(gid, &mut probe).is_some() {
        return true;
    }
    if face.is_color_glyph(gid) || face.glyph_svg_image(gid).is_some() {
        return true;
    }
    (16..=256)
        .step_by(16)
        .any(|ppem| face.glyph_raster_image(gid, ppem).is_some())
}

fn is_font_file(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|ext| ext.to_str()) else {
        return false;
    };
    FONT_EXTENSIONS
        .iter()
        .any(|candidate| ext.eq_ignore_ascii_case(candidate))
}

fn file_name_lower(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn collect_dir(
    dir: &Path,
    depth: usize,
    out: &mut Vec<PathBuf>,
    seen: &mut HashSet<PathBuf>,
) {
    if depth > MAX_SCAN_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            collect_dir(&path, depth + 1, out, seen);
        } else if file_type.is_file() || file_type.is_symlink() {
            if !is_font_file(&path) {
                continue;
            }
            // /system/fonts 下的很多字体是指向 /product/fonts 的软链接；按真实路径去重，
            // 避免同一个字体被检查两遍。
            let canonical = std::fs::canonicalize(&path).unwrap_or(path);
            if !canonical.is_file() {
                continue;
            }
            if seen.insert(canonical.clone()) {
                out.push(canonical);
            }
        }
    }
}

/// 列出所有候选字体文件的真实路径（只读目录，不读文件内容）。
fn collect_font_files(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for dir in dirs {
        collect_dir(dir, 0, &mut out, &mut seen);
    }
    out
}

/// 缺字回退时的候选顺序：小体积的符号 / 数学 / emoji 字体优先，
/// 接着是覆盖广的 OEM 字体、CJK，最后才是其余字体。
fn fallback_score(path: &Path) -> u8 {
    let name = file_name_lower(path);
    if name.contains("emoji") {
        return 0;
    }
    if name.contains("symbol") || name.contains("math") || name.contains("dingbat") {
        return 1;
    }
    if name.contains("misansvf") || name.contains("misansl3") || name.contains("misansc") {
        return 2;
    }
    if name.contains("cjk")
        || name.contains("hans")
        || name.contains("sourcehan")
        || name.contains("notosanssc")
    {
        return 3;
    }
    if name.contains("misans")
        || name.contains("notosans")
        || name.contains("notoserif")
        || name.contains("roboto")
        || name.contains("droidsans")
    {
        return 4;
    }
    5
}

/// 启动挑中文主字体时的文件顺序：先看最可能包含完整简体中文字形的文件名。
fn primary_score(path: &Path) -> u8 {
    let name = file_name_lower(path);
    if name.contains("notosanscjk")
        || name.contains("notosanssc")
        || name.contains("sourcehansans")
    {
        return 0;
    }
    if name.contains("cjk") || name.contains("hans") {
        return 1;
    }
    if name.contains("misansvf") || name.contains("misansl3") || name.contains("misansc") {
        return 2;
    }
    if name.contains("droidsansfallback") {
        return 3;
    }
    if name.contains("emoji") || name.contains("symbol") {
        return 90;
    }
    10
}

fn sort_files(paths: &mut [PathBuf], score: fn(&Path) -> u8) {
    paths.sort_by(|a, b| score(a).cmp(&score(b)).then_with(|| a.cmp(b)));
}

/// 读取一个字体面的 family / typographic family 名（用于匹配 `PREFERRED_FAMILIES`）。
fn family_names(face: &Face<'_>) -> Vec<String> {
    let mut names = Vec::new();
    for name in face.names() {
        if name.name_id != ttf_parser::name_id::FAMILY
            && name.name_id != ttf_parser::name_id::TYPOGRAPHIC_FAMILY
        {
            continue;
        }
        if let Some(text) = name.to_string() {
            if !text.is_empty() && !names.contains(&text) {
                names.push(text);
            }
        }
    }
    names
}

fn preferred_rank(names: &[String], preferred: &[&str]) -> Option<usize> {
    preferred.iter().position(|candidate| {
        names
            .iter()
            .any(|name| name.eq_ignore_ascii_case(candidate))
    })
}

fn pick_cjk_font_in(dirs: &[PathBuf], preferred: &[&str]) -> Option<(String, FontData)> {
    let mut files = collect_font_files(dirs);
    sort_files(&mut files, primary_score);
    let probe = '中';

    // 最高优先级（rank）的候选；同一 rank 只看第一个。只保留胜出文件的 mmap，
    // 失败 / 落选的映射在作用域结束时释放。
    let mut best: Option<(usize, String, FaceKey, Arc<Mmap>)> = None;
    let mut best_has_cjk: Option<(String, FaceKey, Arc<Mmap>)> = None;

    for path in files {
        let Ok(file) = File::open(&path) else {
            continue;
        };
        // SAFETY: 只读映射系统字体文件（系统分区文件不会被本进程改写）；
        // mmap 的生命周期由下面的 Arc 持有，不会在解析期间失效。
        let Ok(mmap) = (unsafe { Mmap::map(&file) }) else {
            continue;
        };
        let mmap = Arc::new(mmap);
        let face_count = ttf_parser::fonts_in_collection(&mmap)
            .unwrap_or(1)
            .min(MAX_FACES_PER_FILE);
        for index in 0..face_count {
            let Ok(face) = Face::parse(&mmap, index) else {
                continue;
            };
            if !glyph_supported(&face, probe) {
                continue;
            }
            let names = family_names(&face);
            let family = names
                .first()
                .cloned()
                .unwrap_or_else(|| file_name_lower(&path));
            let key = FaceKey {
                path: path.clone(),
                index,
            };
            match preferred_rank(&names, preferred) {
                Some(rank) => {
                    if best.as_ref().is_none_or(|(best_rank, ..)| rank < *best_rank) {
                        best = Some((rank, family, key, Arc::clone(&mmap)));
                        // Android 上 PREFERRED_FAMILIES 前几项（微软雅黑 / 苹方）不存在；
                        // 命中 Noto Sans CJK SC（rank 4）就可以停止，不必把几百个字体
                        // 的 name 表都解析一遍。
                        if rank <= 4 {
                            break;
                        }
                    }
                }
                None => {
                    if best_has_cjk.is_none() {
                        best_has_cjk = Some((family, key, Arc::clone(&mmap)));
                    }
                }
            }
        }
        if best.as_ref().is_some_and(|(rank, ..)| *rank <= 4) {
            break;
        }
    }

    let chosen = if let Some((_, family, key, mmap)) = best {
        Some((family, key, mmap))
    } else {
        best_has_cjk
    };
    let (family, key, mmap) = chosen?;
    let _ = PRIMARY_FACE.set(key.clone());
    // Android 系统字体（Noto Sans CJK / MiSans / OEM 字体）的垂直度量差异很大：
    // Noto Sans CJK SC 的 hhea ascent 是 1.16em、行高 1.448em，而桌面基准
    // 微软雅黑 UI 是 1.0156em / 1.27em。全站大量文字按雅黑 UI 的度量手写了
    // 行顶偏移（`center.y - 8` 等）和两行块高度，直接用 Noto 的度量会让
    // 字形在行框里整体下沉 0.11em（13pt 约 1.5pt），居中容器里也偏低。
    // 文字尺寸 / 字形不变，只把整张字体面的行度量归一到桌面基准，这样
    // `widgets::text` 的固定行顶、egui Label 的行高和按 galley 居中的分组栏
    // 在 Android 上与桌面按同一套度量排版。失败则退回原始字体，不会丢字。
    let data = normalized_font_data(&key).unwrap_or_else(|| {
        eprintln!(
            "[theme] 安卓字体垂直度量归一失败，沿用原始度量：{}",
            key.path.display()
        );
        FontData::from_blob(mmap, key.index)
    });
    Some((family, data))
}

/// 桌面基准字体 Microsoft YaHei UI 的 hhea 垂直度量（2080 / -521 @ 2048）。
/// 全站文字偏移、行高、egui Label 块高度都按这套度量排版。
const REFERENCE_ASCENT_EM: f32 = 2080.0 / 2048.0;
const REFERENCE_DESCENT_EM: f32 = -521.0 / 2048.0;

/// 以私有写时复制映射打开选中的系统字体面，把 hhea / OS/2 的垂直度量换成
/// 桌面基准。只改行度量、不改字形；系统分区里的字体文件本身不会被写。
fn normalized_font_data(key: &FaceKey) -> Option<FontData> {
    let file = File::open(&key.path).ok()?;
    // SAFETY: 只读打开的系统字体文件，MAP_PRIVATE 的写入只落在本进程的
    // 私有页，不会回写 /system 或 /product；映射由 FontData 里的 Arc 持有。
    let mut mmap = unsafe { memmap2::MmapOptions::new().map_copy(&file) }.ok()?;
    let units_per_em = Face::parse(&*mmap, key.index).ok()?.units_per_em();
    normalize_vertical_metrics(&mut mmap, key.index, units_per_em)?;
    eprintln!(
        "[theme] 安卓主字体垂直度量已归一到桌面基准：{}（face {}）",
        key.path.display(),
        key.index
    );
    let blob: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(mmap);
    Some(FontData::from_blob(blob, key.index))
}

/// 把 `face_index` 这一面的 hhea 与 OS/2 垂直度量写成桌面基准（单位：字体单位）。
/// 返回 None 表示字体文件结构不符合预期，调用方应保留原始字体。
fn normalize_vertical_metrics(data: &mut [u8], face_index: u32, units_per_em: u16) -> Option<()> {
    let upm = f32::from(units_per_em);
    if upm <= 0.0 {
        return None;
    }
    let ascent = i16::try_from((REFERENCE_ASCENT_EM * upm).round() as i32).ok()?;
    let descent = i16::try_from((REFERENCE_DESCENT_EM * upm).round() as i32).ok()?;
    let face = face_offset(data, face_index)?;

    let (hhea, hhea_len) = table_range(data, face, b"hhea")?;
    if hhea_len < 10 {
        return None;
    }
    data[hhea + 4..hhea + 6].copy_from_slice(&ascent.to_be_bytes());
    data[hhea + 6..hhea + 8].copy_from_slice(&descent.to_be_bytes());
    data[hhea + 8..hhea + 10].copy_from_slice(&0i16.to_be_bytes());

    // 开了 USE_TYPO_METRICS 的字体（部分 OEM / 可变字体），skrifa 会改用
    // sTypoAscender / sTypoDescender / sTypoLineGap，两处一起写才是同一套度量。
    if let Some((os2, os2_len)) = table_range(data, face, b"OS/2") {
        if os2_len >= 74 {
            data[os2 + 68..os2 + 70].copy_from_slice(&ascent.to_be_bytes());
            data[os2 + 70..os2 + 72].copy_from_slice(&descent.to_be_bytes());
            data[os2 + 72..os2 + 74].copy_from_slice(&0i16.to_be_bytes());
        }
    }
    Some(())
}

/// TTC 集合文件的第 `face_index` 个字体面在文件中的偏移；单字体文件只有 0 号面。
fn face_offset(data: &[u8], face_index: u32) -> Option<usize> {
    if !data.starts_with(b"ttcf") {
        return (face_index == 0).then_some(0);
    }
    let count = u32::from_be_bytes(data.get(8..12)?.try_into().ok()?) as usize;
    let index = usize::try_from(face_index).ok()?;
    if index >= count {
        return None;
    }
    let entry = 12usize.checked_add(index.checked_mul(4)?)?;
    let offset = u32::from_be_bytes(data.get(entry..entry + 4)?.try_into().ok()?) as usize;
    (offset < data.len()).then_some(offset)
}

/// sfnt 表目录里 `tag` 表的 (文件偏移, 长度)，越界视为结构异常。
fn table_range(data: &[u8], face: usize, tag: &[u8; 4]) -> Option<(usize, usize)> {
    let num_tables = u16::from_be_bytes(data.get(face + 4..face + 6)?.try_into().ok()?) as usize;
    for i in 0..num_tables {
        let record = face.checked_add(12usize.checked_add(i.checked_mul(16)?)?)?;
        let entry = data.get(record..record.checked_add(16)?)?;
        if &entry[0..4] != tag {
            continue;
        }
        let offset = u32::from_be_bytes(entry[8..12].try_into().ok()?) as usize;
        let length = u32::from_be_bytes(entry[12..16].try_into().ok()?) as usize;
        if offset.checked_add(length)? > data.len() {
            return None;
        }
        return Some((offset, length));
    }
    None
}

/// 在 Android 系统字体目录里找一个含中文字形的面作为主字体。
///
/// `preferred` 是 `theme::PREFERRED_FAMILIES`（按观感排序）；找不到匹配族名时
/// 退到第一个含「中」字形的面。只保留选中的那一个字体文件的 mmap。
pub fn pick_cjk_font(preferred: &[&str]) -> Option<(String, FontData)> {
    let dirs: Vec<PathBuf> = SYSTEM_FONT_DIRS.iter().map(PathBuf::from).collect();
    pick_cjk_font_in(&dirs, preferred)
}

struct ProviderState {
    /// 第一次缺字时才建立的字体文件列表（只存路径）。
    files: Option<Vec<PathBuf>>,
    /// 字符 → 命中的字体面（`None` = 扫过全部字体也没有，避免反复扫）。
    chars: HashMap<char, Option<FaceKey>>,
    /// 真正被交给 epaint 的字体面；只有这些 mmap 会长期驻留。
    fonts: HashMap<FaceKey, FontData>,
    /// 已加载字体面的使用顺序：新缺字先在这些已映射字体里找，通常能立刻命中。
    loaded_order: Vec<FaceKey>,
}

/// 按字符懒加载的 Android 系统字体 provider。
pub struct LazyFontProvider {
    dirs: Vec<PathBuf>,
    state: Mutex<ProviderState>,
}

impl LazyFontProvider {
    pub fn new(dirs: Vec<PathBuf>) -> Self {
        Self {
            dirs,
            state: Mutex::new(ProviderState {
                files: None,
                chars: HashMap::new(),
                fonts: HashMap::new(),
                loaded_order: Vec::new(),
            }),
        }
    }

    /// Android 默认系统字体目录。
    pub fn android() -> Self {
        Self::new(SYSTEM_FONT_DIRS.iter().map(PathBuf::from).collect())
    }

    fn insert_for(
        key: &FaceKey,
        fonts: &HashMap<FaceKey, FontData>,
        family: &FontFamily,
    ) -> Option<FontInsert> {
        let data = fonts.get(key)?.clone();
        let name = format!("android:{}:{}", key.path.to_string_lossy(), key.index);
        Some(FontInsert::new(
            &name,
            data,
            vec![InsertFontFamily {
                family: family.clone(),
                priority: FontPriority::Lowest,
            }],
        ))
    }

    fn find_in_loaded(
        fonts: &HashMap<FaceKey, FontData>,
        loaded_order: &[FaceKey],
        c: char,
    ) -> Option<FaceKey> {
        for key in loaded_order {
            let Some(data) = fonts.get(key) else {
                continue;
            };
            let Ok(face) = Face::parse(data.bytes(), data.index) else {
                continue;
            };
            if glyph_supported(&face, c) {
                return Some(key.clone());
            }
        }
        None
    }
}

impl FontProvider for LazyFontProvider {
    fn font_for(&self, request: &FallbackRequest<'_>) -> Option<FontInsert> {
        let c = request.cluster.chars().next()?;
        // 只给正文 / 命名正文族（ui-medium / ui-bold / ui-mono…）兜底；
        // tgico / telegram-symbols / sparkle 这种私有图标族缺字就让调用方走既有降级，
        // 不能从系统字体里随便捞一个同码点的字形污染图标。
        if let FontFamily::Name(name) = request.family {
            if !name.starts_with("ui-") {
                return None;
            }
        }

        let mut state = match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };

        if let Some(cached) = state.chars.get(&c).cloned() {
            return cached.and_then(|key| Self::insert_for(&key, &state.fonts, request.family));
        }

        // 先查已经加载过的备用字体面（已 mmap，命中通常是一次 cmap 查询）。
        if let Some(key) = Self::find_in_loaded(&state.fonts, &state.loaded_order, c) {
            state.chars.insert(c, Some(key.clone()));
            return Self::insert_for(&key, &state.fonts, request.family);
        }

        // 分开借用字段：扫描过程中要往 fonts / loaded_order 里插入。
        let ProviderState {
            files,
            chars,
            fonts,
            loaded_order,
        } = &mut *state;
        if files.is_none() {
            let mut collected = collect_font_files(&self.dirs);
            sort_files(&mut collected, fallback_score);
            eprintln!(
                "[theme] 安卓系统字体按需回退：候选 {} 个字体文件（尚未加载）",
                collected.len()
            );
            *files = Some(collected);
        }

        let mut found: Option<FaceKey> = None;
        if let Some(paths) = files.as_ref() {
            for path in paths {
                let Ok(file) = File::open(path) else {
                    continue;
                };
                // SAFETY: 只读映射系统字体文件（系统分区文件不会被本进程改写）；
                // 未命中的 Mmap 在本轮迭代结束即释放，命中的交给 FontData 持有。
                let Ok(mmap) = (unsafe { Mmap::map(&file) }) else {
                    continue;
                };
                let face_count = ttf_parser::fonts_in_collection(&mmap)
                    .unwrap_or(1)
                    .min(MAX_FACES_PER_FILE);
                for index in 0..face_count {
                    let key = FaceKey {
                        path: path.clone(),
                        index,
                    };
                    if PRIMARY_FACE.get() == Some(&key) || fonts.contains_key(&key) {
                        continue;
                    }
                    let Ok(face) = Face::parse(&mmap, index) else {
                        continue;
                    };
                    if glyph_supported(&face, c) {
                        // 只有命中时才把文件映射包进 FontData 长期持有。
                        let data = FontData::from_blob(Arc::new(mmap), index);
                        fonts.insert(key.clone(), data);
                        loaded_order.push(key.clone());
                        found = Some(key);
                        break;
                    }
                }
                if found.is_some() {
                    break;
                }
            }
        }

        chars.insert(c, found.clone());
        found.and_then(|key| Self::insert_for(&key, fonts, request.family))
    }
}

/// 给当前 egui 上下文注册 Android 按需系统字体 provider。
pub fn font_provider() -> Arc<dyn FontProvider> {
    Arc::new(LazyFontProvider::android())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tdeeeg-android-fonts-{}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("创建测试目录");
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/fonts/tgico.ttf");
        std::fs::copy(src, dir.join("tgico.ttf")).expect("复制测试字体");
        dir
    }

    #[test]
    fn glyph_coverage_checks_real_glyphs() {
        let bytes = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/fonts/tgico.ttf"),
        )
        .expect("读取内置图标字体");
        let face = Face::parse(&bytes, 0).expect("解析内置图标字体");
        assert!(glyph_supported(&face, '\u{E900}'));
        assert!(!glyph_supported(&face, '中'));
    }

    #[test]
    fn provider_loads_only_on_missing_char_and_caches() {
        let dir = fixture_dir("lazy");
        std::fs::write(dir.join("not-a-font.txt"), b"junk").expect("写非字体文件");
        let provider = LazyFontProvider::new(vec![dir.clone()]);

        {
            let state = provider.state.lock().expect("锁状态");
            assert!(state.files.is_none(), "构造 provider 时不能扫描字体目录");
            assert!(state.fonts.is_empty(), "构造时不能加载任何字体");
        }

        let request = FallbackRequest {
            cluster: "\u{E900}",
            family: &FontFamily::Proportional,
        };
        let first = provider.font_for(&request).expect("图标字体应提供该字形");
        assert!(first.name.starts_with("android:"));
        assert!(!first.data.bytes().is_empty());
        {
            let state = provider.state.lock().expect("锁状态");
            assert_eq!(state.fonts.len(), 1, "只加载命中字符的那一个字体");
            assert_eq!(
                state.files.as_ref().map(Vec::len),
                Some(1),
                "非字体文件不应进入候选列表"
            );
        }

        let second = provider.font_for(&request).expect("缓存命中");
        assert_eq!(first.name, second.name);

        // 图标专用字体族不参与系统回退。
        let icon_family = FontFamily::Name("tgico".into());
        let icon_request = FallbackRequest {
            cluster: "\u{E901}",
            family: &icon_family,
        };
        assert!(provider.font_for(&icon_request).is_none());

        // 全目录都找不到的字形必须返回 None 并缓存负结果，不能报错或反复扫。
        let missing = FallbackRequest {
            cluster: "中",
            family: &FontFamily::Proportional,
        };
        assert!(provider.font_for(&missing).is_none());
        {
            let state = provider.state.lock().expect("锁状态");
            assert_eq!(state.chars.get(&'中'), Some(&None));
            assert_eq!(state.fonts.len(), 1);
        }
        assert!(provider.font_for(&missing).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn primary_picker_returns_none_without_cjk_font() {
        let dir = fixture_dir("no-cjk");
        let result = pick_cjk_font_in(&[dir.clone()], &["Noto Sans CJK SC"]);
        assert!(result.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn fixture_font() -> Vec<u8> {
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/fonts/tgico.ttf"))
            .expect("读取内置字体")
    }

    /// 把同一个 TTF 复制成 N 个面的最小 TTC：每个面的表目录独立、表偏移改成
    /// 相对 TTC 文件开头，这样改 1 号面的 hhea 不会顺带改到 0 号面。
    fn ttc_with_repeated_face(ttf: &[u8], faces: usize) -> Vec<u8> {
        let header_len = 12 + faces * 4;
        let stride = (ttf.len() + 3) & !3;
        let mut out = vec![0u8; header_len + stride * faces];
        out[0..4].copy_from_slice(b"ttcf");
        out[4..8].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        out[8..12].copy_from_slice(&(faces as u32).to_be_bytes());
        let num_tables = u16::from_be_bytes([ttf[4], ttf[5]]) as usize;
        for face in 0..faces {
            let base = header_len + face * stride;
            out[12 + face * 4..16 + face * 4].copy_from_slice(&(base as u32).to_be_bytes());
            out[base..base + ttf.len()].copy_from_slice(ttf);
            for i in 0..num_tables {
                let record = base + 12 + i * 16;
                let old = u32::from_be_bytes(
                    out[record + 8..record + 12]
                        .try_into()
                        .expect("表偏移 4 字节"),
                ) as usize;
                out[record + 8..record + 12].copy_from_slice(&((old + base) as u32).to_be_bytes());
            }
        }
        out
    }

    fn expected_metrics(upm: u16) -> (i16, i16) {
        (
            (REFERENCE_ASCENT_EM * f32::from(upm)).round() as i16,
            (REFERENCE_DESCENT_EM * f32::from(upm)).round() as i16,
        )
    }

    /// 归一后 hhea 的 ascent / descent / lineGap 必须与桌面基准雅黑 UI 一致。
    #[test]
    fn vertical_metrics_follow_desktop_reference() {
        let mut font = fixture_font();
        let upm = Face::parse(&font, 0).expect("解析内置字体").units_per_em();
        normalize_vertical_metrics(&mut font, 0, upm).expect("归一垂直度量");
        let face = Face::parse(&font, 0).expect("解析归一后的字体");
        let (ascent, descent) = expected_metrics(upm);
        assert_eq!(face.ascender(), ascent);
        assert_eq!(face.descender(), descent);
        assert_eq!(face.line_gap(), 0);
        let row_height_em = f32::from(face.ascender() - face.descender()) / f32::from(upm);
        assert!(
            (row_height_em - 1.27).abs() < 1.0 / f32::from(upm),
            "行高应回到桌面基准 1.27em，实际 {row_height_em}em"
        );
    }

    /// TTC 只改指定的面：设备上的 Noto Sans CJK / MiSans 都是集合文件或中间面。
    #[test]
    fn ttc_face_metrics_are_patched_independently() {
        let ttc = ttc_with_repeated_face(&fixture_font(), 2);
        let upm = Face::parse(&ttc, 1).expect("解析 1 号面").units_per_em();
        let original_face0 = Face::parse(&ttc, 0).expect("解析 0 号面").ascender();
        let mut patched = ttc.clone();
        normalize_vertical_metrics(&mut patched, 1, upm).expect("归一 1 号面");
        let face0 = Face::parse(&patched, 0).expect("解析未改动的 0 号面");
        let face1 = Face::parse(&patched, 1).expect("解析已改动的 1 号面");
        assert_eq!(face0.ascender(), original_face0, "不能动到其它字体面");
        let (ascent, descent) = expected_metrics(upm);
        assert_eq!(face1.ascender(), ascent);
        assert_eq!(face1.descender(), descent);
        assert_eq!(face1.line_gap(), 0);
    }

    #[test]
    fn normalize_rejects_missing_face_index() {
        let ttc = ttc_with_repeated_face(&fixture_font(), 2);
        let mut unchanged = ttc.clone();
        assert!(normalize_vertical_metrics(&mut unchanged, 7, 1000).is_none());
        assert_eq!(unchanged, ttc, "越界的面不应改写任何字节");
    }

    /// epaint 真的按归一后的 hhea 排行高：20pt 的行盒应为桌面基准的 1.27em。
    #[test]
    fn patched_font_lays_out_with_desktop_row_height() {
        use eframe::egui::{
            self, Color32, FontData, FontDefinitions, FontFamily, FontId, Pos2, Rect, Vec2,
        };
        let mut bytes = fixture_font();
        let upm = Face::parse(&bytes, 0).expect("解析内置字体").units_per_em();
        normalize_vertical_metrics(&mut bytes, 0, upm).expect("归一垂直度量");
        let mut fonts = FontDefinitions::default();
        fonts
            .font_data
            .insert("probe".to_owned(), Arc::new(FontData::from_owned(bytes)));
        fonts
            .families
            .insert(FontFamily::Proportional, vec!["probe".to_owned()]);
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(240.0, 120.0))),
            ..Default::default()
        };
        let mut row_height = 0.0;
        let mut output = ctx.run_pass(input, |ctx| {
            ctx.root_ui(|ui| {
                let galley = ui.painter().layout_no_wrap(
                    "\u{E900}".to_owned(),
                    FontId::proportional(20.0),
                    Color32::WHITE,
                );
                row_height = galley.size().y;
            });
        });
        // 字体 / 纹理 delta 不落地会触发 epaint 的调试断言。
        output.textures_delta.clear();
        let expected = (REFERENCE_ASCENT_EM - REFERENCE_DESCENT_EM) * 20.0;
        assert!(
            (row_height - expected).abs() < 0.5,
            "20pt 行高应为 {expected}pt，实际 {row_height}pt"
        );
    }
}
