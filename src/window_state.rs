//! 窗口位置 / 尺寸记忆：`<数据目录>/window.json`，启动恢复、几何变化防抖保存、退出兜底。
//!
//! 为什么不走 eframe 的 persistence feature：默认构建关闭了该 feature（会额外引入 ron /
//! 系统目录持久化），且本项目数据目录是可便携 / 可自定义的，几何应该跟数据目录走。
//!
//! 单位约定：一律 egui 逻辑点，与 `ViewportBuilder::with_position` / `with_inner_size`、
//! `ViewportInfo::outer_rect` / `inner_rect` 同口径（DPI 变化后按逻辑尺寸恢复，观感一致）。
//!
//! 单位依据（egui 0.37 源码）：
//! - `egui-0.37.0/src/data/input/viewport_info.rs`：`ViewportInfo` 的文档写明
//!   「All units are in ui "points"」，并且可以由 native physical pixels 用
//!   `pixels_per_point` 换算；`inner_rect` 是内容区（content rectangle），
//!   `outer_rect` 是「content rectangle plus decoration chrome」（内容区 + 装饰边框），
//!   两个 rect 的坐标都是「monitor space」，即多屏坐标系里的屏幕坐标。
//! - `egui-winit-0.37.0/src/lib.rs` 的 `inner_rect_in_points` / `outer_rect_in_points`
//!   把 `window.inner_position()` / `outer_position()` 的物理像素除以
//!   `pixels_per_point`，证实上面两个 rect 就是逻辑点。
//! - `egui-0.37.0/src/viewport.rs`：`with_position` 是「initial "outer" position … where
//!   the top-left corner of the frame/chrome should be」，`with_inner_size` 是窗口内容区
//!   尺寸；egui-winit 建窗时分别换成 `LogicalPosition::new(zoom_factor * x, …)` /
//!   `LogicalSize::new(zoom_factor * …)`，同一套逻辑点。
//!
//! 所以：保存 `outer_rect.min`（外框左上角）+ `inner_rect.size()`（内容区尺寸），恢复时
//! 直接喂 `with_position` / `with_inner_size`；`ViewportCommand::OuterPosition` 同口径
//! （egui-winit 的该命令分支会乘 `pixels_per_point` 换成物理像素）。
//!
//! 文件格式（serde_json）：
//!
//! `{"schema":1,"position":[x,y],"inner_size":[w,h],"maximized":false}`
//!
//! 写入用「临时文件 + rename」原子替换；读的时候文件缺失 / JSON 损坏 / 数值非有限
//! （NaN、inf）/ 内框尺寸超出 [760x480, 10000] 一律当作「没有可恢复的几何」，
//! 回落到 main.rs 里的默认值。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use eframe::egui::{self, Rect};

/// 文件名（放在数据目录里，与 settings.json / accounts.json 同级）。
const FILE_NAME: &str = "window.json";
/// 文件格式版本：破坏性改动才 +1；新增字段靠 `#[serde(default)]` 兼容。
const SCHEMA: u32 = 1;
/// 最小内框尺寸：与 main.rs 的 `with_min_inner_size([760.0, 480.0])` 一致，
/// 比它更小的值不可能是本窗口写出来的（损坏数据 / 手改出错），按 None 处理。
const MIN_INNER_SIZE: [f32; 2] = [760.0, 480.0];
/// 内框尺寸上限：显示器再大也不会超过 10000 逻辑点，超过按损坏处理。
const MAX_INNER_SIZE: f32 = 10000.0;
/// 几何变化阈值：位置或尺寸任一维差超过 1 逻辑点才算「变了」（避开 DPI / 取整噪声）。
const CHANGE_THRESHOLD: f32 = 1.0;
/// 防抖：最后一次几何变化之后静置这么久才落盘（拖动窗口时不会每帧写文件）。
const DEBOUNCE: Duration = Duration::from_millis(1500);
/// 写盘失败后的重试间隔（避免每帧都刷一条错误日志）。
const RETRY_INTERVAL: Duration = Duration::from_secs(5);
/// 屏幕外校正最多尝试的帧数：init 时视口信息可能还没到，交给 tick 补做；约 2 秒后放弃。
const MAX_CORRECTION_ATTEMPTS: u8 = 120;

/// 持久化的窗口几何（egui 逻辑点）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SavedWindow {
    /// 外框左上角。
    pub position: [f32; 2],
    /// 内框尺寸（与 `with_inner_size` 同口径）。
    pub inner_size: [f32; 2],
    /// 上次是否最大化；恢复时先给普通几何再置最大化。
    pub maximized: bool,
}

// ── 文件读写 ─────────────────────────────────────────────────────

/// 落盘 / 读盘的 JSON 文档，字段名就是文件里的键名（对外格式见模块注释）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct WindowFile {
    /// 格式版本；缺字段按当前版本处理
    #[serde(default = "default_schema")]
    schema: u32,
    /// 外框左上角（逻辑点）
    position: [f32; 2],
    /// 内容区尺寸（逻辑点）
    inner_size: [f32; 2],
    /// 是否最大化
    #[serde(default)]
    maximized: bool,
}

fn default_schema() -> u32 {
    SCHEMA
}

/// 读 `<data_dir>/window.json`；缺文件 / 损坏 / 明显非法值返回 None。
pub fn load(data_dir: &Path) -> Option<SavedWindow> {
    match read_file(data_dir) {
        Ok(Some(saved)) => {
            eprintln!(
                "[window] 恢复窗口几何：位置=({:.1}, {:.1}) 内框=({:.1}x{:.1}) 最大化={}",
                saved.position[0],
                saved.position[1],
                saved.inner_size[0],
                saved.inner_size[1],
                saved.maximized
            );
            Some(saved)
        }
        Ok(None) => None,
        Err(error) => {
            eprintln!("[window] {error}（本次不恢复窗口几何，用默认尺寸）");
            None
        }
    }
}

/// 读取并解析窗口几何：`Ok(None)` = 文件不存在（第一次启动），`Err` = 文件损坏 / 版本过新。
///
/// 单独拆出来是为了给 `init` 用：那边只要落盘基线值，不需要重复打印 load 的日志。
fn read_file(data_dir: &Path) -> Result<Option<SavedWindow>, String> {
    let path = data_dir.join(FILE_NAME);
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("读取 {} 失败：{error}", path.display())),
    };
    decode(&raw).map(Some)
}

/// 把 JSON 文本解码成几何；非法值返回 Err（错误文案直接进日志）。
fn decode(raw: &str) -> Result<SavedWindow, String> {
    let file: WindowFile =
        serde_json::from_str(raw).map_err(|error| format!("window.json 解析失败：{error}"))?;
    if file.schema > SCHEMA {
        return Err(format!(
            "window.json 版本 {} 高于当前支持的 {SCHEMA}，忽略",
            file.schema
        ));
    }
    validate(file.position, file.inner_size, file.maximized).ok_or_else(|| {
        format!(
            "window.json 里的窗口几何不合法（position={:?} inner_size={:?}），忽略",
            file.position, file.inner_size
        )
    })
}

/// 编码成一行 JSON（字段顺序固定，方便手看 / 手改）。
fn encode(saved: &SavedWindow) -> Result<String, String> {
    let file = WindowFile {
        schema: SCHEMA,
        position: saved.position,
        inner_size: saved.inner_size,
        maximized: saved.maximized,
    };
    serde_json::to_string(&file).map_err(|error| format!("窗口几何序列化失败：{error}"))
}

/// 原子写盘：先写 `window.json.tmp`，再 rename 覆盖（断电不会留半截文件）。
fn write_file(data_dir: &Path, saved: &SavedWindow) -> Result<(), String> {
    use std::io::Write;

    let json = encode(saved)?;
    if let Err(error) = std::fs::create_dir_all(data_dir) {
        return Err(format!("创建数据目录 {} 失败：{error}", data_dir.display()));
    }
    let path = data_dir.join(FILE_NAME);
    let tmp = path.with_extension("json.tmp");
    {
        let mut file = std::fs::File::create(&tmp)
            .map_err(|error| format!("写入 {} 失败：{error}", tmp.display()))?;
        file.write_all(json.as_bytes())
            .map_err(|error| format!("写入 {} 失败：{error}", tmp.display()))?;
        let _ = file.sync_all();
    }
    std::fs::rename(&tmp, &path).map_err(|error| {
        let _ = std::fs::remove_file(&tmp);
        format!("替换 {} 失败：{error}", path.display())
    })
}

// ── 启动视口 ─────────────────────────────────────────────────────

/// 把保存的几何套到启动视口上（位置 / 内框尺寸 / 最大化）。
pub fn apply_viewport(
    builder: egui::ViewportBuilder,
    saved: &SavedWindow,
) -> egui::ViewportBuilder {
    let mut builder = builder
        .with_position(saved.position)
        .with_inner_size(saved.inner_size);
    if saved.maximized {
        // 位置 / 尺寸先给普通几何，再单独置最大化：从最大化还原时窗口要回到原来那块，
        // 而不是跑到 (0,0) 或直接铺满。
        builder = builder.with_maximized(true);
    }
    builder
}

// ── 运行期状态 ───────────────────────────────────────────────────

/// 一帧的视口采样（从 egui 的 `ViewportInfo` 里摘出来，便于单测）。
#[derive(Debug, Clone, Copy)]
struct Sample {
    /// 外框矩形（屏幕坐标、逻辑点）；平台不给位置时为 None
    outer: Option<Rect>,
    /// 内容区矩形（屏幕坐标、逻辑点）
    inner: Option<Rect>,
    /// 是否最大化；None = 这一帧平台没报（保持上一次状态）
    maximized: Option<bool>,
    /// 这一帧窗口是否可见（最小化 / 被完全遮挡时为 false，此时不采样几何）
    visible: bool,
}

impl Sample {
    /// 这一帧可落盘的「普通（非最大化）几何」。
    ///
    /// 最小化 / 隐藏 / 平台没给 rect / 尺寸非法时返回 None：保留上一次的有效几何，
    /// 绝不把窗口藏起来时的可疑坐标覆盖进去。
    fn normal_geometry(&self) -> Option<SavedWindow> {
        if !self.visible {
            return None;
        }
        let outer = self.outer?;
        let inner = self.inner?;
        validate(
            [outer.min.x, outer.min.y],
            [inner.width(), inner.height()],
            false,
        )
    }
}

/// 窗口几何跟踪器：普通几何 + 最大化标记 + 落盘基线 + 防抖计时。
///
/// 拆成结构体（而不是一堆 static）是为了让单测能直接构造它，所有判定都是纯函数。
#[derive(Debug)]
struct Tracker {
    /// 最近一次「普通（非最大化）」几何；None = 还没采到过有效几何
    normal: Option<SavedWindow>,
    /// 当前是否最大化
    maximized: bool,
    /// 上一帧的文档（判断这一帧有没有动，防抖按最后一次变化重新计时）
    last_seen: Option<SavedWindow>,
    /// 上次成功落盘（或启动时文件里）的值；None = 文件不存在 / 损坏
    persisted: Option<SavedWindow>,
    /// 防抖起点：最后一次几何变化的时间
    dirty_since: Option<Instant>,
    /// 上次写盘失败的时间（退避用）
    last_fail: Option<Instant>,
}

impl Tracker {
    fn new(baseline: Option<SavedWindow>) -> Self {
        Self {
            // normal 只存普通几何，最大化标记单独放 maximized
            normal: baseline.map(|saved| SavedWindow {
                maximized: false,
                ..saved
            }),
            maximized: baseline.is_some_and(|saved| saved.maximized),
            last_seen: baseline,
            persisted: baseline,
            dirty_since: None,
            last_fail: None,
        }
    }

    /// 当前应该写进文件的值（普通几何 + 当前最大化标记）。
    fn document(&self) -> Option<SavedWindow> {
        self.normal.map(|normal| SavedWindow {
            maximized: self.maximized,
            ..normal
        })
    }

    /// 采样一帧：更新普通几何 / 最大化标记，并维护防抖计时。
    fn observe(&mut self, sample: &Sample, now: Instant) {
        if let Some(maximized) = sample.maximized {
            self.maximized = maximized;
        }
        if !self.maximized {
            // 最大化时 egui 报的是最大化后的外框，不能写进普通几何；
            // 最小化 / 隐藏 / 没有 rect 时 normal_geometry 自己返回 None。
            if let Some(normal) = sample.normal_geometry() {
                self.normal = Some(normal);
            }
        }

        let document = self.document();
        let moved = match (self.last_seen, document) {
            (Some(previous), Some(current)) => {
                previous.maximized != current.maximized || changed_enough(&previous, &current)
            }
            (None, Some(_)) => true,
            _ => false,
        };
        if moved {
            // 真防抖：每次变化都把计时器重置，最后一次变化后静置 DEBOUNCE 才落盘
            self.dirty_since = Some(now);
        }
        if !needs_write(self.persisted.as_ref(), document.as_ref()) {
            // 又变回和落盘值一致（例如拖动后放回原位）：取消这次待写
            self.dirty_since = None;
        }
        self.last_seen = document;
    }

    /// 到点该写盘时返回要写的文档；没变化 / 还在防抖 / 正在失败退避时返回 None。
    fn take_due(&mut self, now: Instant) -> Option<SavedWindow> {
        if !write_due(self.dirty_since, now) {
            return None;
        }
        if self
            .last_fail
            .is_some_and(|failed_at| now.saturating_duration_since(failed_at) < RETRY_INTERVAL)
        {
            return None;
        }
        self.document()
    }

    /// 记录一次成功写盘。
    fn mark_written(&mut self, saved: SavedWindow) {
        self.persisted = Some(saved);
        self.dirty_since = None;
        self.last_fail = None;
    }

    /// 记录一次写盘失败（退避 RETRY_INTERVAL 再试）。
    fn mark_failed(&mut self, now: Instant) {
        self.last_fail = Some(now);
        self.dirty_since = Some(now);
    }

    /// 退出 / 隐藏到托盘前的兜底：与落盘值不同就返回当前文档，否则 None（幂等）。
    fn pending_flush(&self) -> Option<SavedWindow> {
        let document = self.document()?;
        needs_write(self.persisted.as_ref(), Some(&document)).then_some(document)
    }
}

/// 进程级状态：init 之后才有；tick / flush 在 init 之前是 no-op。
struct State {
    /// 数据目录：init 时解析一次（用户改数据目录要重启才生效，见 paths::set_custom_data_dir）
    data_dir: PathBuf,
    /// 主窗口句柄（Windows）；屏幕外校正用
    hwnd: Option<isize>,
    /// 几何跟踪器
    tracker: Tracker,
    /// 屏幕外校正已经尝试过的帧数
    correction_attempts: u8,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// 屏幕外校正只做一次。init 时 egui 视口信息可能还没到（第一帧之前），
/// 改成「尝试到成功一次为止」，由 tick 补做。
static OFFSCREEN_CORRECTED: AtomicBool = AtomicBool::new(false);

// ── 判定用的纯函数（单测直接测这些）────────────────────────────────

/// 几何合法性：非有限值（NaN / inf）与尺寸越界都算损坏。
fn validate(position: [f32; 2], inner_size: [f32; 2], maximized: bool) -> Option<SavedWindow> {
    if !position[0].is_finite() || !position[1].is_finite() {
        return None;
    }
    if !inner_size[0].is_finite() || !inner_size[1].is_finite() {
        return None;
    }
    if inner_size[0] < MIN_INNER_SIZE[0] || inner_size[1] < MIN_INNER_SIZE[1] {
        return None;
    }
    if inner_size[0] > MAX_INNER_SIZE || inner_size[1] > MAX_INNER_SIZE {
        return None;
    }
    Some(SavedWindow {
        position,
        inner_size,
        maximized,
    })
}

/// 位置或尺寸有任一维变化超过 `CHANGE_THRESHOLD`（逻辑点）。
fn changed_enough(previous: &SavedWindow, current: &SavedWindow) -> bool {
    let moved = (previous.position[0] - current.position[0]).abs() > CHANGE_THRESHOLD
        || (previous.position[1] - current.position[1]).abs() > CHANGE_THRESHOLD;
    let resized = (previous.inner_size[0] - current.inner_size[0]).abs() > CHANGE_THRESHOLD
        || (previous.inner_size[1] - current.inner_size[1]).abs() > CHANGE_THRESHOLD;
    moved || resized
}

/// 要不要写盘：最大化标记变了必写；几何变化幅度超过阈值才写；
/// 当前没有有效几何（None）时什么都不写，避免把文件清空。
fn needs_write(persisted: Option<&SavedWindow>, current: Option<&SavedWindow>) -> bool {
    let Some(current) = current else {
        return false;
    };
    match persisted {
        None => true,
        Some(persisted) => {
            persisted.maximized != current.maximized || changed_enough(persisted, current)
        }
    }
}

/// 防抖是否到点：必须有过变化（dirty_since 为 Some）且静置满 `DEBOUNCE`。
fn write_due(dirty_since: Option<Instant>, now: Instant) -> bool {
    match dirty_since {
        Some(dirty_since) => now.saturating_duration_since(dirty_since) >= DEBOUNCE,
        None => false,
    }
}

/// 轴对齐矩形（逻辑点），只用于「窗口还在不在屏幕上」的纯判定。
#[derive(Debug, Clone, Copy, PartialEq)]
struct Area {
    min: [f32; 2],
    size: [f32; 2],
}

impl Area {
    fn from_min_size(min: [f32; 2], size: [f32; 2]) -> Self {
        Self { min, size }
    }

    fn max(&self) -> [f32; 2] {
        [self.min[0] + self.size[0], self.min[1] + self.size[1]]
    }

    /// 两个轴对齐矩形是否有面积上的交集（只贴边不算：窗口整块滑出屏幕就该被判定为屏幕外）。
    fn intersects(&self, other: &Area) -> bool {
        let (own_max, other_max) = (self.max(), other.max());
        self.min[0] < other_max[0]
            && other.min[0] < own_max[0]
            && self.min[1] < other_max[1]
            && other.min[1] < own_max[1]
    }
}

/// 窗口是否完全在所有屏幕之外（和任意一块屏幕有交集就算在屏内）。
fn offscreen(window: &Area, screens: &[Area]) -> bool {
    !screens.iter().any(|screen| window.intersects(screen))
}

/// 居中位置：((屏幕 - 窗口) / 2)；屏幕比窗口还小时贴左上角，不摆负坐标。
fn centered_position(screen: [f32; 2], window: [f32; 2]) -> [f32; 2] {
    [
        ((screen[0] - window[0]) * 0.5).max(0.0),
        ((screen[1] - window[1]) * 0.5).max(0.0),
    ]
}

// ── 屏幕外校正 ───────────────────────────────────────────────────

/// 一次校正的结论。
#[derive(Debug, Clone, Copy, PartialEq)]
enum Correction {
    /// 窗口至少和一块屏幕相交，什么都不用做
    InBounds,
    /// 窗口在所有屏幕之外：挪到这里的左上角（逻辑点）
    MoveTo([f32; 2]),
    /// 这一帧信息不够（egui 视口信息还没来 / 系统调用失败），下一帧再试
    Unknown,
}

/// eframe 建窗后调用一次：记录数据目录与 HWND，并做一次「窗口在屏幕外」校正。
///
/// 重复调用会重置跟踪器（当前实现只在 `App::new` 里调一次）。
pub fn init(ctx: &egui::Context, hwnd: Option<isize>) {
    let data_dir = crate::paths::resolve_data_dir();
    // 用启动时文件里的值当落盘基线：主程序已经用 load() 恢复过几何，
    // 这里再读一次（静默）是为了「没变化就不写盘」，不让每次启动都重写 window.json。
    let baseline = read_file(&data_dir).ok().flatten();
    let state = State {
        data_dir,
        hwnd,
        tracker: Tracker::new(baseline),
        correction_attempts: 0,
    };
    if let Ok(mut slot) = STATE.lock() {
        *slot = Some(state);
    } else {
        eprintln!("[window] 窗口几何状态锁已损坏，本次不记忆窗口位置 / 尺寸");
        return;
    }
    correct_offscreen_once(ctx);
}

/// 每帧采样视口几何：变化后防抖写盘。
pub fn tick(ctx: &egui::Context) {
    // 屏幕外校正：init 时视口信息可能还没到，这里尝试到成功一次为止（受帧数上限约束）。
    correct_offscreen_once(ctx);

    let sample = ctx.input(|input| {
        let viewport = input.viewport();
        Sample {
            outer: viewport.outer_rect,
            inner: viewport.inner_rect,
            maximized: viewport.maximized,
            // 最小化 / 被完全遮挡时不采样几何（平台没报时按可见处理）
            visible: viewport.visible().unwrap_or(true),
        }
    });

    let Ok(mut guard) = STATE.lock() else {
        return;
    };
    let Some(state) = guard.as_mut() else {
        return;
    };
    let now = Instant::now();
    state.tracker.observe(&sample, now);
    let Some(document) = state.tracker.take_due(now) else {
        return;
    };
    match write_file(&state.data_dir, &document) {
        Ok(()) => {
            state.tracker.mark_written(document);
            eprintln!(
                "[window] 已保存窗口几何：位置=({:.1}, {:.1}) 内框=({:.1}x{:.1}) 最大化={}",
                document.position[0],
                document.position[1],
                document.inner_size[0],
                document.inner_size[1],
                document.maximized
            );
        }
        Err(error) => {
            eprintln!("[window] 保存窗口几何失败：{error}");
            state.tracker.mark_failed(now);
        }
    }
}

/// 立即写盘（隐藏到托盘 / 退出兜底）；幂等：没有变化或没有有效几何时不写。
pub fn flush() {
    let Ok(mut guard) = STATE.lock() else {
        return;
    };
    let Some(state) = guard.as_mut() else {
        return;
    };
    let Some(document) = state.tracker.pending_flush() else {
        return;
    };
    match write_file(&state.data_dir, &document) {
        Ok(()) => {
            state.tracker.mark_written(document);
            eprintln!(
                "[window] 已保存窗口几何：位置=({:.1}, {:.1}) 内框=({:.1}x{:.1}) 最大化={}",
                document.position[0],
                document.position[1],
                document.inner_size[0],
                document.inner_size[1],
                document.maximized
            );
        }
        Err(error) => eprintln!("[window] 保存窗口几何失败：{error}"),
    }
}

/// 做一次屏幕外校正，判定成功之后不再执行。
///
/// - Windows：`MonitorFromWindow(HWND, MONITOR_DEFAULTTONULL)` 返回无效句柄 = 窗口不在
///   任何屏幕上；居中用 `GetSystemMetrics(SM_CXSCREEN/SM_CYSCREEN)`（物理像素）除以
///   `ctx.pixels_per_point()` 换成逻辑点。
/// - 其它平台（以及 Windows 上意外拿不到 HWND 时）退回 egui 视口信息：
///   `outer_rect` 与「(0,0) + `monitor_size`」矩形完全不相交就居中。
fn correct_offscreen_once(ctx: &egui::Context) {
    if OFFSCREEN_CORRECTED.load(Ordering::Relaxed) {
        return;
    }
    let (hwnd, attempts) = {
        let Ok(mut guard) = STATE.lock() else {
            return;
        };
        let Some(state) = guard.as_mut() else {
            return;
        };
        (state.hwnd, state.correction_attempts)
    };

    match offscreen_correction(ctx, hwnd) {
        Correction::InBounds => {
            OFFSCREEN_CORRECTED.store(true, Ordering::Relaxed);
            eprintln!("[window] 窗口在屏幕内，无需位置校正");
        }
        Correction::MoveTo(position) => {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(
                position[0],
                position[1],
            )));
            OFFSCREEN_CORRECTED.store(true, Ordering::Relaxed);
            eprintln!(
                "[window] 窗口在所有屏幕之外，已移回屏幕中心：({:.1}, {:.1})",
                position[0], position[1]
            );
        }
        Correction::Unknown => {
            // 第一帧之前拿不到视口信息：下一帧再试。试够 MAX_CORRECTION_ATTEMPTS 帧
            // 就放弃，避免在这个平台上每帧都撞一次系统 API。
            let attempts = attempts.saturating_add(1);
            let give_up = attempts >= MAX_CORRECTION_ATTEMPTS;
            if let Ok(mut guard) = STATE.lock() {
                if let Some(state) = guard.as_mut() {
                    state.correction_attempts = attempts;
                }
            }
            if give_up {
                OFFSCREEN_CORRECTED.store(true, Ordering::Relaxed);
                eprintln!("[window] 拿不到窗口 / 屏幕尺寸，放弃屏幕外位置校正");
            }
        }
    }
}

/// 平台分发：Windows 有 HWND 时走 `MonitorFromWindow`，否则退回 egui 视口信息。
fn offscreen_correction(ctx: &egui::Context, hwnd: Option<isize>) -> Correction {
    #[cfg(windows)]
    if let Some(hwnd) = hwnd {
        return windows_correction(ctx, hwnd);
    }
    // 非 Windows 平台没有 HWND（window::hwnd_from 恒为 None），也就没有系统调用可用。
    #[cfg(not(windows))]
    let _ = hwnd;
    viewport_correction(ctx)
}

/// Windows：用 `MonitorFromWindow` 判断窗口是否落在任何一块屏幕之外。
#[cfg(windows)]
fn windows_correction(ctx: &egui::Context, hwnd: isize) -> Correction {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONULL};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, GetWindowRect, SM_CXSCREEN, SM_CYSCREEN,
    };

    let handle = HWND(hwnd as *mut core::ffi::c_void);
    // SAFETY: hwnd 来自 winit 已创建的主窗口，窗口在 App 生命周期内一直有效；
    // 这里全是只读查询，没有前置条件。
    let monitor = unsafe { MonitorFromWindow(handle, MONITOR_DEFAULTTONULL) };
    if !monitor.is_invalid() {
        return Correction::InBounds;
    }

    // MONITOR_DEFAULTTONULL 返回 NULL = 窗口不与任何显示器相交，这时才算新位置。
    let pixels_per_point = ctx.pixels_per_point();
    if !pixels_per_point.is_finite() || pixels_per_point <= 0.0 {
        return Correction::Unknown;
    }

    let mut rect = RECT::default();
    // SAFETY: 同上；GetWindowRect 只写我们传进去的 RECT。
    if unsafe { GetWindowRect(handle, &mut rect) }.is_err() {
        return Correction::Unknown;
    }
    let window_size = [
        (rect.right - rect.left) as f32 / pixels_per_point,
        (rect.bottom - rect.top) as f32 / pixels_per_point,
    ];
    if window_size[0] <= 0.0 || window_size[1] <= 0.0 {
        return Correction::Unknown;
    }

    // GetSystemMetrics 报的是主屏的物理像素，除以 pixels_per_point 换成逻辑点
    // （与 egui 视口 / ViewportCommand 同一口径）。
    // SAFETY: GetSystemMetrics 只读系统度量，没有前置条件。
    let primary = unsafe { [GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)] };
    let screen = [
        primary[0] as f32 / pixels_per_point,
        primary[1] as f32 / pixels_per_point,
    ];
    if screen[0] <= 0.0 || screen[1] <= 0.0 {
        return Correction::Unknown;
    }
    Correction::MoveTo(centered_position(screen, window_size))
}

/// 非 Windows（以及拿不到 HWND 时）的退回方案：只信 egui 报的视口矩形。
fn viewport_correction(ctx: &egui::Context) -> Correction {
    let (outer, monitor_size) = ctx.input(|input| {
        let viewport = input.viewport();
        (viewport.outer_rect, viewport.monitor_size)
    });
    let (Some(outer), Some(monitor_size)) = (outer, monitor_size) else {
        return Correction::Unknown;
    };
    if !monitor_size.x.is_finite()
        || !monitor_size.y.is_finite()
        || monitor_size.x <= 0.0
        || monitor_size.y <= 0.0
    {
        return Correction::Unknown;
    }
    let window = Area::from_min_size([outer.min.x, outer.min.y], [outer.width(), outer.height()]);
    if window.size[0] <= 0.0 || window.size[1] <= 0.0 {
        return Correction::Unknown;
    }
    // 只有一块「以 (0,0) 为左上角、尺寸 = monitor_size」的屏幕：这正是
    // ViewportInfo::monitor_size 的定义（当前显示器的逻辑尺寸）。多屏原点偏移在这条
    // 退回路径上拿不到（Windows 主路径走 MonitorFromWindow，能覆盖所有屏幕）。
    let screen = Area::from_min_size([0.0, 0.0], [monitor_size.x, monitor_size.y]);
    if !offscreen(&window, &[screen]) {
        return Correction::InBounds;
    }
    Correction::MoveTo(centered_position(
        [monitor_size.x, monitor_size.y],
        window.size,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试用的矩形（逻辑点）。
    fn rect(min: [f32; 2], size: [f32; 2]) -> Rect {
        Rect::from_min_size(egui::pos2(min[0], min[1]), egui::vec2(size[0], size[1]))
    }

    /// 普通窗口的一帧采样：外框与内容区同尺寸（无边框窗口两者本来就接近）。
    fn sample_at(position: [f32; 2], size: [f32; 2], maximized: bool) -> Sample {
        Sample {
            outer: Some(rect(position, size)),
            inner: Some(rect(position, size)),
            maximized: Some(maximized),
            visible: true,
        }
    }

    fn saved(position: [f32; 2], size: [f32; 2], maximized: bool) -> SavedWindow {
        SavedWindow {
            position,
            inner_size: size,
            maximized,
        }
    }

    /// 编码 → 写盘 → 读盘 → 解码 的完整往返，同时钉住文件里的字段名。
    #[test]
    fn file_roundtrip_encodes_documented_format() {
        let dir =
            std::env::temp_dir().join(format!("tdeeeg-window-state-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let value = saved([-12.5, 34.0], [1180.0, 700.5], true);
        write_file(&dir, &value).expect("写入 window.json");

        let raw = std::fs::read_to_string(dir.join(FILE_NAME)).expect("读 window.json");
        assert!(raw.contains("\"schema\":1"), "字段缺失：{raw}");
        assert!(raw.contains("\"position\""), "字段缺失：{raw}");
        assert!(raw.contains("\"inner_size\""), "字段缺失：{raw}");
        assert!(raw.contains("\"maximized\":true"), "字段缺失：{raw}");
        assert!(
            !dir.join("window.json.tmp").exists(),
            "临时文件应该已经被 rename 掉"
        );

        assert_eq!(read_file(&dir).expect("解析 window.json"), Some(value));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 缺文件 = None（第一次启动）；损坏 JSON / 非法尺寸 / 版本过新 = Err。
    #[test]
    fn decode_rejects_broken_json_and_bad_sizes() {
        let dir = std::env::temp_dir().join(format!(
            "tdeeeg-window-state-missing-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(read_file(&dir).expect("缺文件不是错误"), None);
        let _ = std::fs::remove_dir_all(&dir);

        assert!(decode("{broken").is_err());
        assert!(decode("").is_err());
        // 少 position：反序列化直接失败
        assert!(decode(r#"{"schema":1,"inner_size":[1100,680]}"#).is_err());
        // 内框尺寸低于最小窗口（760x480）
        assert!(decode(r#"{"schema":1,"position":[0,0],"inner_size":[700,680]}"#).is_err());
        assert!(decode(r#"{"schema":1,"position":[0,0],"inner_size":[1100,300]}"#).is_err());
        // 超过 10000
        assert!(decode(r#"{"schema":1,"position":[0,0],"inner_size":[12000,680]}"#).is_err());
        // 版本比当前支持的新：不猜语义，直接忽略
        assert!(decode(r#"{"schema":99,"position":[0,0],"inner_size":[1100,680]}"#).is_err());
        // 缺 maximized 视为 false、缺 schema 按当前版本（老文件 / 手写文件兼容）
        assert_eq!(
            decode(r#"{"position":[-4,-16],"inner_size":[1100,680]}"#).expect("兼容缺省字段"),
            saved([-4.0, -16.0], [1100.0, 680.0], false)
        );
    }

    /// NaN / inf / 越界尺寸都不合法；边界值本身合法。
    #[test]
    fn validate_rejects_non_finite_and_out_of_range() {
        assert!(validate([f32::NAN, 0.0], [1100.0, 680.0], false).is_none());
        assert!(validate([0.0, f32::NAN], [1100.0, 680.0], false).is_none());
        assert!(validate([0.0, 0.0], [f32::INFINITY, 680.0], false).is_none());
        assert!(validate([0.0, 0.0], [1100.0, f32::NEG_INFINITY], false).is_none());
        assert!(validate([0.0, 0.0], [MIN_INNER_SIZE[0] - 1.0, 680.0], false).is_none());
        assert!(validate([0.0, 0.0], [1100.0, MAX_INNER_SIZE + 1.0], false).is_none());
        assert_eq!(
            validate([0.0, 0.0], MIN_INNER_SIZE, false),
            Some(saved([0.0, 0.0], [760.0, 480.0], false))
        );
        assert_eq!(
            validate([0.0, 0.0], [MAX_INNER_SIZE, MAX_INNER_SIZE], true),
            Some(saved([0.0, 0.0], [10000.0, 10000.0], true))
        );
    }

    /// 最大化时 egui 报的是铺满后的外框：绝不能覆盖上一次的普通几何。
    #[test]
    fn maximized_sample_keeps_normal_geometry() {
        let baseline = saved([120.0, 80.0], [1100.0, 680.0], false);
        let mut tracker = Tracker::new(Some(baseline));
        let now = Instant::now();

        tracker.observe(&sample_at([120.0, 80.0], [1100.0, 680.0], false), now);
        assert_eq!(tracker.document(), Some(baseline));
        assert!(
            tracker.dirty_since.is_none(),
            "几何没变化时不该进入待写状态"
        );

        tracker.observe(
            &sample_at([-8.0, -8.0], [1936.0, 1056.0], true),
            now + Duration::from_millis(200),
        );
        let document = tracker.document().expect("最大化后仍要有普通几何");
        assert_eq!(
            document.position, baseline.position,
            "最大化不能覆盖普通位置"
        );
        assert_eq!(
            document.inner_size, baseline.inner_size,
            "最大化不能覆盖普通尺寸"
        );
        assert!(document.maximized);
        assert!(tracker.dirty_since.is_some());

        // 防抖到点后写的是「普通几何 + maximized=true」
        let due = now + Duration::from_millis(200) + DEBOUNCE;
        assert_eq!(
            tracker.take_due(due),
            Some(SavedWindow {
                maximized: true,
                ..baseline
            })
        );
    }

    /// 最小化 / 隐藏时平台常不报 rect（或报可疑坐标）：保留上一次的有效几何。
    #[test]
    fn minimized_or_hidden_sample_keeps_last_geometry() {
        let baseline = saved([100.0, 100.0], [1000.0, 600.0], false);
        let mut tracker = Tracker::new(Some(baseline));
        let now = Instant::now();

        let hidden = Sample {
            outer: Some(rect([3000.0, 2000.0], [1000.0, 600.0])),
            inner: Some(rect([3000.0, 2000.0], [1000.0, 600.0])),
            maximized: Some(false),
            visible: false,
        };
        tracker.observe(&hidden, now);
        assert_eq!(tracker.document(), Some(baseline));

        let minimized = Sample {
            outer: None,
            inner: None,
            maximized: Some(false),
            visible: false,
        };
        tracker.observe(&minimized, now + Duration::from_millis(50));
        assert_eq!(tracker.document(), Some(baseline));
        assert!(tracker.dirty_since.is_none(), "不可见时不该标脏");
    }

    /// 防抖判定 + 是否需要写盘（>1pt 才写）。
    #[test]
    fn write_decision_is_debounced_and_thresholded() {
        let now = Instant::now();
        assert!(!write_due(None, now), "没有变化就不写");
        assert!(!write_due(Some(now), now));
        assert!(!write_due(Some(now - Duration::from_millis(1400)), now));
        assert!(write_due(Some(now - Duration::from_millis(1600)), now));

        let base = saved([0.0, 0.0], [1100.0, 680.0], false);
        let tiny = saved([0.5, -0.5], [1100.5, 679.5], false);
        let moved = saved([2.0, 0.0], [1100.0, 680.0], false);
        let resized = saved([0.0, 0.0], [1104.0, 680.0], false);
        assert!(!needs_write(Some(&base), Some(&base)));
        assert!(
            !needs_write(Some(&base), Some(&tiny)),
            "1pt 以内的抖动不写盘"
        );
        assert!(needs_write(Some(&base), Some(&moved)));
        assert!(needs_write(Some(&base), Some(&resized)));
        assert!(needs_write(
            Some(&base),
            Some(&SavedWindow {
                maximized: true,
                ..base
            })
        ));
        assert!(needs_write(None, Some(&base)));
        assert!(
            !needs_write(Some(&base), None),
            "没有有效几何时不能把文件清空"
        );
    }

    /// 拖动过程中防抖计时器要重置，不能每帧 / 每秒写文件。
    #[test]
    fn debounce_restarts_while_window_is_moving() {
        let baseline = saved([0.0, 0.0], [1100.0, 680.0], false);
        let mut tracker = Tracker::new(Some(baseline));
        let start = Instant::now();

        tracker.observe(&sample_at([0.0, 0.0], [1100.0, 680.0], false), start);
        assert!(tracker
            .take_due(start + Duration::from_millis(1000))
            .is_none());

        // 还在拖：再变一次，计时器从这一刻重新开始
        tracker.observe(
            &sample_at([40.0, 20.0], [1100.0, 680.0], false),
            start + Duration::from_millis(1000),
        );
        assert!(
            tracker
                .take_due(start + Duration::from_millis(1600))
                .is_none(),
            "拖动中不能落盘"
        );
        let document = tracker
            .take_due(start + Duration::from_millis(1000) + DEBOUNCE)
            .expect("静置满防抖时长后应该写盘");
        assert_eq!(document.position, [40.0, 20.0]);
        assert!(!document.maximized);
    }

    /// 屏幕外判定是纯矩形相交；居中位置贴左上角兜底。
    #[test]
    fn offscreen_detection_is_plain_rect_intersection() {
        let screen = Area::from_min_size([0.0, 0.0], [1920.0, 1080.0]);
        assert!(!offscreen(
            &Area::from_min_size([100.0, 100.0], [1100.0, 680.0]),
            &[screen]
        ));
        // 只压住屏幕右下角也算在屏内
        assert!(!offscreen(
            &Area::from_min_size([1800.0, 900.0], [1100.0, 680.0]),
            &[screen]
        ));
        // 完全在右边 / 下边之外
        assert!(offscreen(
            &Area::from_min_size([2000.0, 100.0], [1100.0, 680.0]),
            &[screen]
        ));
        assert!(offscreen(
            &Area::from_min_size([100.0, 1100.0], [1100.0, 680.0]),
            &[screen]
        ));
        // 完全在左边之外（负坐标）
        assert!(offscreen(
            &Area::from_min_size([-1200.0, 100.0], [1100.0, 680.0]),
            &[screen]
        ));
        // 只贴着屏幕边（共线、没有面积交集）不算在屏内
        assert!(offscreen(
            &Area::from_min_size([1920.0, 100.0], [1100.0, 680.0]),
            &[screen]
        ));

        // 第二块屏幕在左侧：被它接住就不算屏幕外
        let left = Area::from_min_size([-1920.0, 0.0], [1920.0, 1080.0]);
        let on_left = Area::from_min_size([-1500.0, 100.0], [1100.0, 680.0]);
        assert!(!offscreen(&on_left, &[screen, left]));
        assert!(offscreen(&on_left, &[screen]));

        assert_eq!(
            centered_position([1920.0, 1080.0], [1100.0, 680.0]),
            [410.0, 200.0]
        );
        // 窗口比屏幕还大：贴左上角，不摆负坐标
        assert_eq!(
            centered_position([800.0, 600.0], [1100.0, 680.0]),
            [0.0, 0.0]
        );
    }

    /// init 之前 tick / flush 都是 no-op（不能 panic、不能写文件）。
    #[test]
    fn flush_before_init_is_noop() {
        flush();
        assert!(STATE.lock().expect("state 锁").is_none());
    }
}
