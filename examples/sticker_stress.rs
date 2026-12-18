//! WebM 贴纸并发渲染压力测试（仅开发自测用，不入产品路径）。
//!
//! 把 `STRESS_N` 份真实 WebM 贴纸铺成网格，每帧都要求它们**全部**画出来，统计：
//! 帧耗时分布、未画出格数（闪帧 / 不渲染）、CPU 与常驻内存。
//!
//! ```text
//! cargo run --release --example sticker_stress
//! ```
//!
//! 产品路径：进程内 FFmpeg 一次性预解码 + 图集。
//! - `STRESS_DIR`  贴纸目录（默认 `run-data/accounts/2/TDLib/stickers`）
//! - `STRESS_N`    格子数（默认 100）
//! - `STRESS_CELL` 单格逻辑边长 pt（默认 160）
//! - `STRESS_SECS` 统计时长（默认 10s）
//! - `STRESS_WARMUP` 预热时长（默认 8s，等解码器起来）
//! - `STRESS_VSYNC=1` 打开垂直同步（默认关闭，量纯绘制耗时）
use std::path::{Path, PathBuf};
use std::time::Instant;

use eframe::egui;

fn main() -> eframe::Result<()> {
    let dir = std::env::var_os("STRESS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("run-data/accounts/2/TDLib/stickers")
        });
    let limit: usize = env_num("STRESS_N", 100);
    let cell: f32 = env_num("STRESS_CELL", 160.0);
    let secs: f32 = env_num("STRESS_SECS", 10.0);
    let warmup: f32 = env_num("STRESS_WARMUP", 8.0);
    let vsync = std::env::var_os("STRESS_VSYNC").is_some();
    let files = pick_files(&dir, limit);
    if files.is_empty() {
        eprintln!("[stress] {} 下没有可用的 WebM 贴纸", dir.display());
        return Ok(());
    }
    println!(
        "[stress] {} 张贴纸，格子 {}pt，预热 {}s，统计 {}s，vsync={}",
        files.len(),
        cell,
        warmup,
        secs,
        vsync
    );
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1600.0, 900.0])
            .with_title("tdeeeg sticker stress"),
        ..Default::default()
    };
    options.glow_options.vsync = vsync;
    let app = Stress {
        files,
        cell,
        secs: secs as f64,
        warmup: warmup as f64,
        started: Instant::now(),
        last: Instant::now(),
        samples: Vec::new(),
        painted: Vec::new(),
        missing: 0usize,
        side: 0,
        prepared: false,
        done: false,
        backend: "frames".into(),
    };
    eframe::run_native(
        "tdeeeg sticker stress",
        options,
        Box::new(|_cc| Ok(Box::new(app))),
    )
}

fn env_num<T: std::str::FromStr>(key: &str, default: T) -> T {
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

/// 挑真实贴纸：100×100 的贴纸集缩略图体积很小，按文件大小过滤掉。
fn pick_files(dir: &Path, limit: usize) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<(PathBuf, u64)> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("webm"))
        })
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            (meta.len() >= 20 * 1024).then(|| (entry.path(), meta.len()))
        })
        .collect();
    files.sort_by_key(|(path, _)| path.clone());
    let stride = (files.len() / limit.max(1)).max(1);
    files
        .into_iter()
        .step_by(stride)
        .take(limit)
        .map(|(path, _)| path)
        .collect()
}

struct Stress {
    files: Vec<PathBuf>,
    cell: f32,
    secs: f64,
    warmup: f64,
    started: Instant,
    last: Instant,
    samples: Vec<f64>,
    painted: Vec<usize>,
    missing: usize,
    side: u32,
    prepared: bool,
    done: bool,
    backend: String,
}

impl Stress {
    fn report(&mut self) {
        let mut ms: Vec<f64> = self.samples.iter().map(|dt| dt * 1000.0).collect();
        if ms.is_empty() {
            return;
        }
        ms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let pick = |q: f64| ms[((ms.len() - 1) as f64 * q) as usize];
        let avg = ms.iter().sum::<f64>() / ms.len() as f64;
        let painted_avg =
            self.painted.iter().sum::<usize>() as f64 / self.painted.len().max(1) as f64;
        let painted_min = self.painted.iter().copied().min().unwrap_or(0);
        let missed_frames = self.painted.iter().filter(|n| **n < self.files.len()).count();
        println!(
            "[stress] backend={} side={} frames={} avg={:.2}ms p50={:.2} p95={:.2} p99={:.2} max={:.2} fps(avg)={:.1} fps(p95)={:.1} painted_avg={:.1}/{} painted_min={} missing_total={} frames_with_missing={}",
            self.backend,
            self.side,
            ms.len(),
            avg,
            pick(0.50),
            pick(0.95),
            pick(0.99),
            pick(1.0),
            1000.0 / avg,
            1000.0 / pick(0.95).max(0.01),
            painted_avg,
            self.files.len(),
            painted_min,
            self.missing,
            missed_frames,
        );
    }
}

impl eframe::App for Stress {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f64();
        self.last = now;
        let elapsed = now.duration_since(self.started).as_secs_f64();
        if !self.prepared {
            self.prepared = true;
            // 无需预热外部进程：贴纸图集在第一次 paint 时按需提交解码任务。
        }
        if elapsed >= self.warmup + self.secs && !self.done {
            self.done = true;
            self.report();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let measuring = elapsed >= self.warmup && elapsed < self.warmup + self.secs;
        if measuring {
            self.samples.push(dt);
        }
        ui.painter()
            .rect_filled(ui.max_rect(), 0.0, egui::Color32::from_rgb(24, 26, 32));
        let avail = ui.max_rect();
        let gap = 8.0;
        // 全部格子都要进画面：10×10 时单格按窗口自动缩到能放下为止。
        let cols = ((self.files.len() as f64).sqrt().ceil() as usize).max(1);
        let rows = self.files.len().div_ceil(cols);
        let size = self
            .cell
            .min((avail.width() - gap * (cols.saturating_sub(1)) as f32) / cols as f32)
            .min((avail.height() - gap * (rows.saturating_sub(1)) as f32) / rows as f32)
            .max(24.0);
        if self.side == 0 {
            self.side = ((size * ctx.pixels_per_point()).ceil() as u32).clamp(64, 512);
        }
        let side = self.side;
        let mut painted = 0usize;
        let mut visible = 0usize;
        for (index, path) in self.files.iter().enumerate() {
            let col = index % cols;
            let row = index / cols;
            let x = avail.left() + col as f32 * (size + gap);
            let y = avail.top() + row as f32 * (size + gap);
            let rect = egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(size, size));
            visible += 1;
            let ok = tdeeeg_lib::tdlib::media::sticker_video::paint(
                ui,
                path,
                rect,
                egui::Color32::WHITE,
            );
            if ok {
                painted += 1;
            }
        }
        if measuring {
            self.painted.push(painted);
            self.missing += visible.saturating_sub(painted);
        }
        ui.painter().text(
            avail.left_top() + egui::vec2(8.0, 8.0),
            egui::Align2::LEFT_TOP,
            format!(
                "{painted}/{}  {dt:.1}ms  side={side}",
                self.files.len()
            ),
            egui::FontId::monospace(14.0),
            egui::Color32::WHITE,
        );
        ctx.request_repaint();
    }
}
