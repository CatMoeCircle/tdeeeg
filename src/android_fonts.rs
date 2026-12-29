//! Android 系统字体：启动选正文与可用字重，其余字体按「缺什么字符」逐个懒加载。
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
//! 1. 启动时 mmap 候选字体文件，解析表目录、`name` 与 `fvar`，选出正文和
//!    Medium / Bold 字体面；可变字体通过 `wght` 轴派生真实字重；
//! 2. 不把全部字体装进 `FontDefinitions` / epaint：只有主字体链里**真的缺某个字符**时，
//!    epaint 才会调本模块的 [`LazyFontProvider::font_for`]；
//! 3. `font_for` 按候选顺序一次 mmap 一个字体文件，用 `ttf-parser` 检查 cmap 里是否
//!    有这个字符的字形，命中才把该字体面交给 epaint；没命中的映射立即释放；
//! 4. 字体字节不复制进堆：`FontData::from_blob(Arc<Mmap>, index)` 直接共享文件映射，
//!    物理内存由内核按页懒加载。缓存按「字符 + 目标字重」保留命中的字体面，
//!    且 `file → face` 的目录列表本身也是第一次缺字时才扫描。
//!
//! 本模块在非 Android 平台也会编译（只用标准库 + memmap2 + ttf-parser），
//! 方便在桌面跑单测；运行时只有 Android 会注册这个 provider。

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use eframe::egui::{
    epaint::text::VariationCoords, FallbackRequest, FontData, FontFamily, FontInsert, FontPriority,
    FontProvider, InsertFontFamily,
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

/// Android 字体族需要支持的正文 / 字重目标。
///
/// egui 的 `FontId` 没有 `wght` 轴，界面用独立的具名字体族表达字重；
/// 这里同时用于启动时挑字重面和缺字 fallback，避免两者口径漂移。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum WeightTarget {
    Regular,
    Medium,
    Bold,
}

impl WeightTarget {
    fn css_weight(self) -> u16 {
        match self {
            Self::Regular => 400,
            Self::Medium => 500,
            Self::Bold => 700,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Regular => "regular",
            Self::Medium => "medium",
            Self::Bold => "bold",
        }
    }
}

const WGHT_TAG: ttf_parser::Tag = ttf_parser::Tag::from_bytes(b"wght");
const ITAL_TAG: ttf_parser::Tag = ttf_parser::Tag::from_bytes(b"ital");
const SLNT_TAG: ttf_parser::Tag = ttf_parser::Tag::from_bytes(b"slnt");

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

fn collect_dir(dir: &Path, depth: usize, out: &mut Vec<PathBuf>, seen: &mut HashSet<PathBuf>) {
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
    if name.contains("notosanscjk") || name.contains("notosanssc") || name.contains("sourcehansans")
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
            && name.name_id != ttf_parser::name_id::WWS_FAMILY
        {
            continue;
        }
        if let Some(text) = name.to_string() {
            let text = text.trim();
            if !text.is_empty() && !names.iter().any(|name| name == text) {
                names.push(text.to_owned());
            }
        }
    }
    names
}

fn preferred_rank(names: &[String], preferred: &[&str]) -> Option<usize> {
    preferred.iter().position(|candidate| {
        let candidate = normalized_family_name(candidate);
        names
            .iter()
            .any(|name| normalized_family_name(name) == candidate)
    })
}

/// 一个候选字体面的轻量元数据；扫描时只解析表头，未选中的 mmap 会立刻释放。
#[derive(Clone, Debug)]
struct FaceInfo {
    key: FaceKey,
    names: Vec<String>,
    upright: bool,
    weight: u16,
    wght: Option<(f32, f32)>,
    has_cjk: bool,
    path_score: u8,
}

impl FaceInfo {
    fn family_name(&self) -> String {
        self.names
            .first()
            .cloned()
            .unwrap_or_else(|| file_name_lower(&self.key.path))
    }

    fn supports_weight(&self, target: WeightTarget) -> bool {
        let target = f32::from(target.css_weight());
        self.wght
            .is_some_and(|(min, max)| min <= target && target <= max)
    }
}

fn wght_range(face: &Face<'_>) -> Option<(f32, f32)> {
    face.variation_axes()
        .into_iter()
        .find(|axis| axis.tag == WGHT_TAG)
        .map(|axis| (axis.min_value, axis.max_value))
}

fn axis_default(face: &Face<'_>, tag: ttf_parser::Tag) -> Option<f32> {
    face.variation_axes()
        .into_iter()
        .find(|axis| axis.tag == tag)
        .map(|axis| axis.def_value)
}

fn is_upright(face: &Face<'_>) -> bool {
    if face.is_italic() || face.is_oblique() || face.italic_angle() != 0.0 {
        return false;
    }
    if axis_default(face, ITAL_TAG).is_some_and(|value| value >= 0.5) {
        return false;
    }
    !axis_default(face, SLNT_TAG).is_some_and(|value| value.abs() >= 1.0)
}

fn static_weight(face: &Face<'_>) -> u16 {
    let weight = face.weight().to_number();
    if face.is_bold() && weight < 600 {
        700
    } else {
        weight
    }
}

fn face_info(path: &Path, path_score: u8, index: u32, face: &Face<'_>) -> FaceInfo {
    let names = family_names(face);
    FaceInfo {
        key: FaceKey {
            path: path.to_path_buf(),
            index,
        },
        names,
        upright: is_upright(face),
        weight: static_weight(face),
        wght: wght_range(face),
        has_cjk: has_cjk_glyphs(face),
        path_score,
    }
}

fn has_cjk_glyphs(face: &Face<'_>) -> bool {
    ['中', '文', '字', '体', '你', '好']
        .into_iter()
        .all(|c| glyph_supported(face, c))
}

fn primary_rank(info: &FaceInfo, preferred: &[&str]) -> Option<(u16, usize)> {
    if !info.upright || !info.has_cjk {
        return None;
    }
    let rank = preferred_rank(&info.names, preferred).unwrap_or(usize::MAX);
    Some((target_distance(info, WeightTarget::Regular), rank))
}

fn target_matches(info: &FaceInfo, target: WeightTarget) -> bool {
    match target {
        WeightTarget::Regular => info.weight.abs_diff(400) <= 50,
        WeightTarget::Medium => info.weight.abs_diff(500) <= 50,
        WeightTarget::Bold => (600..=900).contains(&info.weight),
    }
}

fn target_is_exact(info: &FaceInfo, target: WeightTarget) -> bool {
    info.weight.abs_diff(target.css_weight()) <= 25
}

fn target_distance(info: &FaceInfo, target: WeightTarget) -> u16 {
    if info.supports_weight(target) {
        return 0;
    }
    let wanted = target.css_weight();
    match target {
        WeightTarget::Bold if info.weight >= 600 => info.weight.abs_diff(700),
        _ => info.weight.abs_diff(wanted),
    }
}

fn source_rank(info: &FaceInfo, target: WeightTarget) -> u8 {
    let exact = target_is_exact(info, target);
    let variable = info.supports_weight(target);
    if exact && !variable {
        0
    } else if variable {
        1
    } else {
        2
    }
}

fn collect_cjk_faces(dirs: &[PathBuf]) -> Vec<FaceInfo> {
    let mut files = collect_font_files(dirs);
    sort_files(&mut files, primary_score);
    let mut faces = Vec::new();

    for path in files {
        let Ok(file) = File::open(&path) else {
            continue;
        };
        // SAFETY: 只读映射系统字体文件（系统分区文件不会被本进程改写）；
        // mmap 的生命周期由下面的 Arc 持有，不会在解析期间失效。
        let Ok(mmap) = (unsafe { Mmap::map(&file) }) else {
            continue;
        };
        let face_count = ttf_parser::fonts_in_collection(&mmap)
            .unwrap_or(1)
            .min(MAX_FACES_PER_FILE);
        for index in 0..face_count {
            let Ok(face) = Face::parse(&mmap, index) else {
                continue;
            };
            let info = face_info(&path, primary_score(&path), index, &face);
            if info.upright && info.has_cjk {
                faces.push(info);
            }
        }
    }
    faces
}

fn pick_primary_face(faces: &[FaceInfo], preferred: &[&str]) -> Option<FaceInfo> {
    // 主字体必须是 upright、含中文字形的 Regular；不能在找到第一个普通字体时
    // 就停：某些 ROM 的 Bold 文件名排在 Regular 前面，且 MiSansVF 不一定在
    // preferred 列表里。
    let mut best: Option<(u16, usize, u8, u32, FaceInfo)> = None;
    for info in faces {
        if let Some((distance, rank)) = primary_rank(info, preferred) {
            let replace =
                best.as_ref()
                    .is_none_or(|(best_distance, best_rank, best_path, best_index, _)| {
                        (distance, rank, info.path_score, info.key.index)
                            < (*best_distance, *best_rank, *best_path, *best_index)
                    });
            if replace {
                best = Some((
                    distance,
                    rank,
                    info.path_score,
                    info.key.index,
                    info.clone(),
                ));
            }
        }
    }
    let primary = best?.4;
    let _ = PRIMARY_FACE.set(primary.key.clone());
    Some(primary)
}

fn target_candidates(
    faces: &[FaceInfo],
    primary: &FaceInfo,
    preferred: &[&str],
    target: WeightTarget,
) -> Vec<usize> {
    let mut candidates: Vec<(u8, u8, u8, u16, u8, u32, usize)> = faces
        .iter()
        .enumerate()
        .filter_map(|(index, info)| {
            let acceptable = target_matches(info, target);
            let variable = info.supports_weight(target);
            if !acceptable && !variable {
                return None;
            }
            let family_rank = u8::from(!same_family(info, primary));
            let preferred_rank = preferred_rank(&info.names, preferred)
                .map_or(u8::MAX, |rank| u8::try_from(rank).unwrap_or(u8::MAX));
            let source_rank = source_rank(info, target);
            Some((
                family_rank,
                preferred_rank,
                source_rank,
                target_distance(info, target),
                info.path_score,
                info.key.index,
                index,
            ))
        })
        .collect();
    candidates.sort_unstable();
    candidates
        .into_iter()
        .map(|candidate| candidate.6)
        .collect()
}

fn same_family(a: &FaceInfo, b: &FaceInfo) -> bool {
    a.names.iter().any(|left| {
        b.names
            .iter()
            .any(|right| normalized_family_name(left) == normalized_family_name(right))
    })
}

fn normalized_family_name(name: &str) -> String {
    let mut name = name.trim().to_ascii_lowercase();
    loop {
        let mut stripped_any = false;
        for suffix in [
            " regular",
            " book",
            " normal",
            " medium",
            " semibold",
            " demibold",
            " bold",
            " extrabold",
            " black",
            " light",
            " italic",
            " oblique",
        ] {
            if let Some(stripped) = name.strip_suffix(suffix) {
                name = stripped.trim_end().to_owned();
                stripped_any = true;
                break;
            }
        }
        if !stripped_any {
            break;
        }
    }
    name
}

fn font_data_for(key: &FaceKey, target: WeightTarget, variable: bool) -> Option<FontData> {
    let mut data = normalized_font_data(key).or_else(|| {
        let file = File::open(&key.path).ok()?;
        let mmap = unsafe { Mmap::map(&file) }.ok()?;
        eprintln!(
            "[theme] 安卓字体垂直度量归一失败，沿用原始度量：{}",
            key.path.display()
        );
        Some(FontData::from_blob(Arc::new(mmap), key.index))
    })?;
    if variable {
        data.tweak.coords = VariationCoords::new([(b"wght", f32::from(target.css_weight()))]);
    }
    Some(data)
}

/// 启动时选出的正文与字重面。
pub struct PickedFonts {
    pub family: String,
    pub regular: FontData,
    pub medium: Option<(String, FontData)>,
    pub bold: Option<(String, FontData)>,
}

fn select_weight_fonts(
    faces: &[FaceInfo],
    preferred: &[&str],
    primary: &FaceInfo,
) -> (Option<(String, FontData)>, Option<(String, FontData)>) {
    let build = |target: WeightTarget| {
        for index in target_candidates(faces, primary, preferred, target) {
            let info = &faces[index];
            let variable = target != WeightTarget::Regular && info.supports_weight(target);
            if let Some(data) = font_data_for(&info.key, target, variable) {
                return Some((info.family_name(), data));
            }
        }
        None
    };
    (build(WeightTarget::Medium), build(WeightTarget::Bold))
}

/// Android 启动时一次扫描：选出正文主字体，并尽量补齐 Medium / Bold 字重面。
pub fn pick_fonts(preferred: &[&str]) -> Option<PickedFonts> {
    let dirs: Vec<PathBuf> = SYSTEM_FONT_DIRS.iter().map(PathBuf::from).collect();
    let faces = collect_cjk_faces(&dirs);
    let primary = pick_primary_face(&faces, preferred)?;
    let regular = font_data_for(
        &primary.key,
        WeightTarget::Regular,
        primary.supports_weight(WeightTarget::Regular),
    )?;
    let (medium, bold) = select_weight_fonts(&faces, preferred, &primary);
    Some(PickedFonts {
        family: primary.family_name(),
        regular,
        medium,
        bold,
    })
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
    let faces = collect_cjk_faces(&dirs);
    let primary = pick_primary_face(&faces, preferred)?;
    let family = primary.family_name();
    let data = font_data_for(
        &primary.key,
        WeightTarget::Regular,
        primary.supports_weight(WeightTarget::Regular),
    )?;
    Some((family, data))
}

struct ProviderState {
    /// 第一次缺字时才建立的字体文件列表（只存路径）。
    files: Option<Vec<PathBuf>>,
    /// 字符 + 目标字重 → 命中的字体面（`None` = 扫过全部字体也没有）。
    chars: HashMap<(char, WeightTarget), Option<FaceKey>>,
    /// 真正被交给 epaint 的字体面；只有这些 mmap 会长期驻留。
    fonts: HashMap<(FaceKey, WeightTarget), FontData>,
    /// 已加载字体面的使用顺序：新缺字先在这些已映射字体里找，通常能立刻命中。
    loaded_order: Vec<(FaceKey, WeightTarget)>,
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
        target: WeightTarget,
        fonts: &HashMap<(FaceKey, WeightTarget), FontData>,
        family: &FontFamily,
    ) -> Option<FontInsert> {
        let data = fonts.get(&(key.clone(), target))?.clone();
        let name = format!(
            "android:{}:{}:{}",
            key.path.to_string_lossy(),
            key.index,
            target.label()
        );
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
        fonts: &HashMap<(FaceKey, WeightTarget), FontData>,
        loaded_order: &[(FaceKey, WeightTarget)],
        c: char,
        target: WeightTarget,
    ) -> Option<(FaceKey, WeightTarget)> {
        for loaded in loaded_order {
            let Some(data) = fonts.get(loaded) else {
                continue;
            };
            let Ok(face) = Face::parse(data.bytes(), data.index) else {
                continue;
            };
            if loaded.1 == target && glyph_supported(&face, c) {
                return Some(loaded.clone());
            }
        }
        None
    }
}

fn requested_weight(family: &FontFamily) -> WeightTarget {
    match family {
        FontFamily::Name(name) if name.as_ref() == "ui-medium" => WeightTarget::Medium,
        FontFamily::Name(name) if name.as_ref() == "ui-bold" || name.as_ref() == "ui-mono-bold" => {
            WeightTarget::Bold
        }
        _ => WeightTarget::Regular,
    }
}

impl FontProvider for LazyFontProvider {
    fn font_for(&self, request: &FallbackRequest<'_>) -> Option<FontInsert> {
        let c = request.cluster.chars().next()?;
        let target = requested_weight(request.family);
        // 只给正文 / 命名正文族（ui-medium / ui-bold / ui-mono…）兜底；
        // telegram-symbols / sparkle 这种私有图标族缺字就让调用方走既有降级，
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

        let cache_key = (c, target);
        if let Some(cached) = state.chars.get(&cache_key).cloned() {
            return cached
                .and_then(|key| Self::insert_for(&key, target, &state.fonts, request.family));
        }

        // 先查已经加载过的备用字体面（已 mmap，命中通常是一次 cmap 查询）。
        if let Some(loaded) = Self::find_in_loaded(&state.fonts, &state.loaded_order, c, target) {
            state.chars.insert(cache_key, Some(loaded.0.clone()));
            return Self::insert_for(&loaded.0, loaded.1, &state.fonts, request.family);
        }

        let mut fallback: Option<(FaceKey, WeightTarget, bool)> = None;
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

        let mut found: Option<(FaceKey, WeightTarget)> = None;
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
                    if PRIMARY_FACE.get() == Some(&key)
                        || fonts.contains_key(&(key.clone(), target))
                    {
                        continue;
                    }
                    let Ok(face) = Face::parse(&mmap, index) else {
                        continue;
                    };
                    if !glyph_supported(&face, c) {
                        continue;
                    }
                    let info = face_info(path, fallback_score(path), index, &face);
                    if !info.upright {
                        continue;
                    }
                    let variable = info.supports_weight(target);
                    if target_matches(&info, target) || variable {
                        let loaded = (key, target);
                        if fonts.contains_key(&loaded) {
                            continue;
                        }
                        let mut data = FontData::from_blob(Arc::new(mmap), index);
                        if variable {
                            data.tweak.coords =
                                VariationCoords::new([(b"wght", f32::from(target.css_weight()))]);
                        }
                        fonts.insert(loaded.clone(), data);
                        loaded_order.push(loaded.clone());
                        found = Some(loaded);
                        break;
                    }
                    if fallback.is_none() {
                        fallback = Some((key, target, variable));
                    }
                }
                if found.is_some() {
                    break;
                }
            }
        }

        if found.is_none() {
            if let Some((key, target, variable)) = fallback {
                let file = File::open(&key.path).ok()?;
                let mmap = unsafe { Mmap::map(&file) }.ok()?;
                let face = Face::parse(&mmap, key.index).ok()?;
                if glyph_supported(&face, c) {
                    let mut data = FontData::from_blob(Arc::new(mmap), key.index);
                    if variable {
                        data.tweak.coords =
                            VariationCoords::new([(b"wght", f32::from(target.css_weight()))]);
                    }
                    let loaded = (key, target);
                    fonts.insert(loaded.clone(), data);
                    loaded_order.push(loaded.clone());
                    found = Some(loaded);
                }
            }
        }

        chars.insert(cache_key, found.as_ref().map(|(key, _)| key.clone()));
        found.and_then(|(key, target)| Self::insert_for(&key, target, fonts, request.family))
    }
}

/// 给当前 egui 上下文注册 Android 按需系统字体 provider。
pub fn font_provider() -> Arc<dyn FontProvider> {
    Arc::new(LazyFontProvider::android())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn windows_font(name: &str) -> Option<PathBuf> {
        let path = PathBuf::from(std::env::var_os("WINDIR")?)
            .join("Fonts")
            .join(name);
        path.is_file().then_some(path)
    }

    #[test]
    fn family_name_strips_style_suffix() {
        assert_eq!(
            normalized_family_name("Noto Sans CJK SC Bold"),
            "noto sans cjk sc"
        );
        assert_eq!(
            normalized_family_name("Noto Sans CJK SC SemiBold"),
            "noto sans cjk sc"
        );
        assert_eq!(
            normalized_family_name("Noto Sans CJK SC"),
            "noto sans cjk sc"
        );
    }

    #[test]
    fn variable_font_supplies_medium_and_bold() {
        let Some(path) = windows_font("NotoSansSC-VF.ttf") else {
            return;
        };
        let file = File::open(&path).expect("打开测试字体");
        let mmap = unsafe { Mmap::map(&file) }.expect("映射测试字体");
        let face = Face::parse(&mmap, 0).expect("解析测试字体");
        let info = face_info(&path, 0, 0, &face);
        assert!(info.has_cjk);
        assert!(info.upright);
        assert!(info.supports_weight(WeightTarget::Regular));
        assert!(info.supports_weight(WeightTarget::Medium));
        assert!(info.supports_weight(WeightTarget::Bold));
        let regular = font_data_for(&info.key, WeightTarget::Regular, true).expect("常规面");
        let medium = font_data_for(&info.key, WeightTarget::Medium, true).expect("中等面");
        let bold = font_data_for(&info.key, WeightTarget::Bold, true).expect("粗体面");
        let coords = |data: &FontData| {
            data.tweak
                .coords
                .as_ref()
                .iter()
                .find(|(tag, _)| tag.to_be_bytes() == *b"wght")
                .map(|(_, value)| *value)
        };
        assert_eq!(coords(&regular), Some(400.0));
        assert_eq!(coords(&medium), Some(500.0));
        assert_eq!(coords(&bold), Some(700.0));
    }

    #[test]
    fn static_bold_font_is_preferred_for_bold_target() {
        let Some(regular_path) = windows_font("Deng.ttf") else {
            return;
        };
        let Some(bold_path) = windows_font("Dengb.ttf") else {
            return;
        };
        let regular = File::open(regular_path).expect("打开常规字体");
        let bold = File::open(bold_path).expect("打开粗体字体");
        let regular_mmap = unsafe { Mmap::map(&regular) }.expect("映射常规字体");
        let bold_mmap = unsafe { Mmap::map(&bold) }.expect("映射粗体字体");
        let regular_face = Face::parse(&regular_mmap, 0).expect("解析常规字体");
        let bold_face = Face::parse(&bold_mmap, 0).expect("解析粗体字体");
        let regular_info = face_info(Path::new("Deng.ttf"), 0, 0, &regular_face);
        let bold_info = face_info(Path::new("Dengb.ttf"), 0, 0, &bold_face);
        let candidates = target_candidates(
            &[regular_info.clone(), bold_info.clone()],
            &regular_info,
            &["DengXian"],
            WeightTarget::Bold,
        );
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0], 1);
        assert!(target_matches(&bold_info, WeightTarget::Bold));
    }

    #[test]
    fn provider_cache_is_partitioned_by_weight() {
        let Some(path) = windows_font("NotoSansSC-VF.ttf") else {
            return;
        };
        let provider = LazyFontProvider::new(vec![path.parent().expect("字体目录").to_path_buf()]);
        let bold_family = FontFamily::Name("ui-bold".into());
        let regular_request = FallbackRequest {
            cluster: "中",
            family: &FontFamily::Proportional,
        };
        let bold_request = FallbackRequest {
            cluster: "中",
            family: &bold_family,
        };
        let regular = provider.font_for(&regular_request).expect("常规回退");
        let bold = provider.font_for(&bold_request).expect("粗体回退");
        assert_ne!(regular.name, bold.name);
        let state = provider.state.lock().expect("锁状态");
        assert_eq!(state.chars.len(), 2);
        assert!(state.chars.contains_key(&('中', WeightTarget::Regular)));
        assert!(state.chars.contains_key(&('中', WeightTarget::Bold)));
    }

    #[test]
    fn variable_weights_rasterize_different_cjk_glyphs() {
        use eframe::egui::{
            epaint::text::{FontDefinitions, FontId, Fonts, TextOptions},
            Color32, FontFamily,
        };

        let Some(path) = windows_font("NotoSansSC-VF.ttf") else {
            return;
        };
        let file = File::open(&path).expect("打开测试字体");
        let mmap = unsafe { Mmap::map(&file) }.expect("映射测试字体");
        let face = Face::parse(&mmap, 0).expect("解析测试字体");
        let info = face_info(&path, 0, 0, &face);

        let mut definitions = FontDefinitions::empty();
        let mut families = Vec::new();
        for (name, target) in [
            ("regular", WeightTarget::Regular),
            ("medium", WeightTarget::Medium),
            ("bold", WeightTarget::Bold),
        ] {
            definitions.font_data.insert(
                name.to_owned(),
                Arc::new(font_data_for(&info.key, target, true).expect("构造字重面")),
            );
            families.push((name, FontFamily::Name(name.into())));
        }
        for (name, family) in &families {
            definitions
                .families
                .insert(family.clone(), vec![(*name).to_owned()]);
        }

        let mut fonts = Fonts::new(TextOptions::default(), definitions);
        let mut signatures = Vec::new();
        for (_, family) in &families {
            let galley = fonts.with_pixels_per_point(1.0).layout_no_wrap(
                "粗体".to_owned(),
                FontId::new(32.0, family.clone()),
                Color32::WHITE,
            );
            let glyph = galley.rows[0].row.glyphs.first().expect("排版后应有字形");
            assert!(!glyph.uv_rect.is_nothing());
            signatures.push((
                glyph.uv_rect.min,
                glyph.uv_rect.max,
                glyph.uv_rect.size,
                glyph.advance_width,
            ));
        }
        assert_ne!(signatures[0], signatures[1]);
        assert_ne!(signatures[0], signatures[2]);
        assert_ne!(signatures[1], signatures[2]);
    }
}
