//! tlottie / Telegram TGS 渲染测试工具。
//!
//! 子命令：
//!   info   <文件或目录...>                       解析元数据
//!   render <输入> <输出.png> [--size N] [--frame F]  渲染单帧（直通 alpha）
//!   sheet  <输入> <输出.png> [--size N] [--cols N] [--tiles N]  采样拼图
//!   gif    <输入> <输出.gif> [--size N] [--fps N]    动画预览
//!   batch  <目录> --out <目录> [--size N] ...        批量渲染 + 报告
//!   bench  <输入> [--size N] [--frames N]            帧耗时基准
//!   play   <文件或目录...> [--display N] [--scale F] [--max-fps N] [--max-size N]
//!          [--refresh Hz] [--seconds S] [--reverse] [--stop-frame N]
//!          [--single-frame N] [--budget MiB] [--prewarm]   播放运行时集成测试

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

mod batch;
mod gifio;
mod play;
mod pngio;
mod sheet;

use lottie_player::{decode as lottie_decode, FrameRenderer};

/// 库错误 -> CLI 字符串。
pub fn decode(raw: &[u8]) -> Result<(Vec<u8>, bool), String> {
    lottie_decode::from_bytes(raw).map_err(|e| e.to_string())
}

/// 单帧渲染器（错误类型适配；实现只在 lottie-player 里）。
pub fn renderer(comp: tlottie::Composition, size: u32) -> Result<FrameRenderer, String> {
    FrameRenderer::new(comp, size).map_err(|e| e.to_string())
}

/// 一次性渲染像素（错误类型适配；alpha_only / 抗锯齿对照测试用）。
pub fn render_pixels(
    json: &[u8],
    size: u32,
    frame: f32,
    alpha_only: bool,
    antialias: bool,
) -> Result<Vec<u32>, String> {
    lottie_player::render_frame_pixels(json, size, frame, alpha_only, antialias)
        .map_err(|e| e.to_string())
}
/// 把 lottie-player 的错误转成 CLI 的 String（工具其余错误本来就是 String）。
pub trait CliResult<T> {
    fn cli(self) -> Result<T, String>;
}

impl<T> CliResult<T> for lottie_player::Result<T> {
    fn cli(self) -> Result<T, String> {
        self.map_err(|e| e.to_string())
    }
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match run(&argv) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn usage() -> &'static str {
    "tgs-render <info|render|sheet|gif|batch|bench> ...\n\
     info   <file-or-dir...>\n\
     render <input> <out.png> [--size N] [--frame F]\n\
     sheet  <input> <out.png> [--size N] [--cols N] [--tiles N]\n\
     gif    <input> <out.gif> [--size N] [--fps N]\n\
     batch  <dir> --out <dir> [--size N] [--tiles N] [--cols N] [--fps N] [--no-gif]\n\
     bench  <input> [--size N] [--frames N]\n\
     play   <file-or-dir...> [--display N] [--scale F] [--max-fps N] [--max-size N]\n\
            [--refresh Hz] [--seconds S] [--reverse] [--stop-frame N]\n\
            [--single-frame N] [--budget MiB] [--prewarm]"
}

struct Cli {
    pos: Vec<String>,
    flags: HashMap<String, String>,
}

impl Cli {
    fn parse(args: &[String]) -> Result<Cli, String> {
        let mut pos = Vec::new();
        let mut flags = HashMap::new();
        let mut i = 0;
        while i < args.len() {
            let item = &args[i];
            if let Some(rest) = item.strip_prefix("--") {
                if matches!(rest, "no-gif" | "reverse" | "prewarm") {
                    flags.insert(rest.to_string(), "1".to_string());
                } else if let Some((key, value)) = rest.split_once('=') {
                    flags.insert(key.to_string(), value.to_string());
                } else {
                    let value = args
                        .get(i + 1)
                        .ok_or_else(|| format!("--{rest} 需要一个取值"))?;
                    flags.insert(rest.to_string(), value.clone());
                    i += 1;
                }
            } else {
                pos.push(item.clone());
            }
            i += 1;
        }
        Ok(Cli { pos, flags })
    }

    fn flag(&self, key: &str) -> Option<&str> {
        self.flags.get(key).map(String::as_str)
    }

    fn num<T: std::str::FromStr>(&self, key: &str, default: T) -> Result<T, String> {
        match self.flag(key) {
            None => Ok(default),
            Some(raw) => raw
                .parse::<T>()
                .map_err(|_| format!("--{key} 的取值无效: {raw}")),
        }
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let Some(cmd) = args.first() else {
        println!("{}", usage());
        return Ok(());
    };
    let cli = Cli::parse(&args[1..])?;
    match cmd.as_str() {
        "info" => cmd_info(&cli),
        "render" => cmd_render(&cli),
        "sheet" => cmd_sheet(&cli),
        "gif" => cmd_gif(&cli),
        "batch" => cmd_batch(&cli),
        "bench" => cmd_bench(&cli),
        "play" => cmd_play(&cli),
        "-h" | "--help" | "help" => {
            println!("{}", usage());
            Ok(())
        }
        other => Err(format!("未知子命令 {other}\n{}", usage())),
    }
}

fn cmd_info(cli: &Cli) -> Result<(), String> {
    let files = collect(&cli.pos)?;
    if files.is_empty() {
        return Err("info 需要至少一个文件或目录".into());
    }
    println!(
        "{:<42} {:>4} {:>9} {:>7} {:>7} {:>9} {:>10}",
        "file", "kind", "size", "fps", "frames", "layers", "duration"
    );
    let mut failed = 0usize;
    for path in &files {
        match inspect(path) {
            Ok(row) => println!("{row}"),
            Err(err) => {
                failed += 1;
                println!("{:<42} ERROR {err}", display_name(path));
            }
        }
    }
    if failed > 0 {
        Err(format!("{failed} 个文件解析失败"))
    } else {
        Ok(())
    }
}

fn inspect(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("读取失败: {e}"))?;
    let (json, is_tgs) = decode(&bytes)?;
    let doc: serde_json::Value =
        serde_json::from_slice(&json).map_err(|e| format!("JSON 无效: {e}"))?;
    let layers = doc
        .get("layers")
        .and_then(|v| v.as_array())
        .map(|v| v.len())
        .unwrap_or(0);
    let comp = tlottie::Composition::parse(&json, &tlottie::Limits::default())
        .map_err(|e| format!("解析失败: {e}"))?;
    Ok(format!(
        "{:<42} {:>4} {:>9} {:>6.1} {:>7} {:>9} {:>9.2}s",
        display_name(path),
        if is_tgs { "tgs" } else { "json" },
        format!("{}x{}", comp.width, comp.height),
        comp.frame_rate,
        comp.frame_count(),
        layers,
        comp.duration_secs()
    ))
}

fn cmd_render(cli: &Cli) -> Result<(), String> {
    let input = cli.pos.first().ok_or("render 需要输入文件")?;
    let out = cli.pos.get(1).ok_or("render 需要输出 png 路径")?;
    let size = cli.num::<u32>("size", 512)?;
    let bytes = std::fs::read(input).map_err(|e| format!("读取 {input} 失败: {e}"))?;
    let (json, _) = decode(&bytes)?;
    let comp = tlottie::Composition::parse(&json, &tlottie::Limits::default())
        .map_err(|e| format!("解析失败: {e}"))?;
    let frames = comp.frame_count();
    let default_frame = (comp.in_point + frames as f32 / 2.0).min((comp.out_point - 1.0).max(comp.in_point));
    let frame = cli.num::<f32>("frame", default_frame)?;
    let mut pl = renderer(comp, size)?;
    pl.render(frame).cli()?;
    pngio::write_rgba(Path::new(out), size, size, &pl.to_rgba8())?;
    println!("{out}: frame {frame} @ {size}x{size}");
    Ok(())
}

fn cmd_sheet(cli: &Cli) -> Result<(), String> {
    let input = cli.pos.first().ok_or("sheet 需要输入文件")?;
    let out = cli.pos.get(1).ok_or("sheet 需要输出 png 路径")?;
    let size = cli.num::<u32>("size", 256)?;
    let cols = cli.num::<usize>("cols", 6)?.max(1);
    let tiles = cli.num::<usize>("tiles", 12)?.max(1);
    let bytes = std::fs::read(input).map_err(|e| format!("读取 {input} 失败: {e}"))?;
    let (json, _) = decode(&bytes)?;
    let comp = tlottie::Composition::parse(&json, &tlottie::Limits::default())
        .map_err(|e| format!("解析失败: {e}"))?;
    let frames = comp.frame_count();
    let indices = batch::tile_indices(frames, tiles);
    let mut pl = renderer(comp, size)?;
    let in_point = pl.composition().in_point;
    let mut images = Vec::new();
    for index in indices {
        pl.render(in_point + index as f32).cli()?;
        images.push(pl.to_rgba8());
    }
    let (w, h, rgba) = sheet::make_sheet(&images, size, cols, 8);
    pngio::write_rgba(Path::new(out), w, h, &rgba)?;
    println!("{out}: {w}x{h}, {} 帧采样", images.len());
    Ok(())
}

fn cmd_gif(cli: &Cli) -> Result<(), String> {
    let input = cli.pos.first().ok_or("gif 需要输入文件")?;
    let out = cli.pos.get(1).ok_or("gif 需要输出 gif 路径")?;
    let size = cli.num::<u32>("size", 192)?;
    let fps = cli.num::<u32>("fps", 20)?.max(1);
    let bytes = std::fs::read(input).map_err(|e| format!("读取 {input} 失败: {e}"))?;
    let (json, _) = decode(&bytes)?;
    let comp = tlottie::Composition::parse(&json, &tlottie::Limits::default())
        .map_err(|e| format!("解析失败: {e}"))?;
    let source_fps = if comp.frame_rate > 0.0 { comp.frame_rate } else { 60.0 };
    let step = ((source_fps / fps as f32).round() as u32).max(1);
    let delay = ((100.0 * step as f32) / source_fps).round().clamp(2.0, 100.0) as u16;
    let frames = comp.frame_count();
    let mut pl = renderer(comp, size)?;
    let in_point = pl.composition().in_point;
    let mut images = Vec::new();
    let mut index = 0u32;
    while index < frames {
        pl.render(in_point + index as f32).cli()?;
        images.push(pl.composite([30, 32, 36]));
        index += step;
    }
    gifio::write_gif(Path::new(out), size, &images, delay)?;
    println!("{out}: {} 帧 @ {size}x{size}", images.len());
    Ok(())
}

fn cmd_batch(cli: &Cli) -> Result<(), String> {
    let input = cli.pos.first().ok_or("batch 需要输入目录")?;
    let out = cli.flag("out").ok_or("batch 需要 --out <目录>")?;
    let opts = batch::Opts {
        size: cli.num::<u32>("size", 256)?.max(32),
        tiles: cli.num::<usize>("tiles", 12)?.max(1),
        cols: cli.num::<usize>("cols", 6)?.max(1),
        gif_fps: cli.num::<u32>("fps", 20)?.max(1),
        gif: cli.flag("no-gif").is_none(),
    };
    batch::run(Path::new(input), Path::new(out), &opts)
}

fn cmd_play(cli: &Cli) -> Result<(), String> {
    let stop_frame = match cli.flags.get("stop-frame") {
        Some(raw) => Some(raw.parse::<u32>().map_err(|_| format!("--stop-frame 取值无效: {raw}"))?),
        None => None,
    };
    let single_frame = match cli.flags.get("single-frame") {
        Some(raw) => Some(raw.parse::<u32>().map_err(|_| format!("--single-frame 取值无效: {raw}"))?),
        None => None,
    };
    let opts = play::Opts {
        display: cli.num::<u32>("display", 256)?.max(16),
        scale: cli.num::<f32>("scale", 1.0)?,
        max_fps: cli.num::<u32>("max-fps", 60)?.max(1),
        max_size: cli.num::<u32>("max-size", 512)?.max(16),
        refresh: cli.num::<u32>("refresh", 60)?.max(1),
        seconds: cli.num::<f64>("seconds", 1.0)?.max(0.05),
        reverse: cli.flag("reverse").is_some(),
        stop_frame,
        single_frame,
        budget_mb: cli.num::<usize>("budget", 64)?.max(1),
        prewarm: cli.flag("prewarm").is_some(),
    };
    play::run(&cli.pos, &opts)
}

fn cmd_bench(cli: &Cli) -> Result<(), String> {
    let input = cli.pos.first().ok_or("bench 需要输入文件")?;
    let size = cli.num::<u32>("size", 320)?;
    let frames = cli.num::<u32>("frames", 120)?.max(1);
    let bytes = std::fs::read(input).map_err(|e| format!("读取 {input} 失败: {e}"))?;
    let (json, _) = decode(&bytes)?;
    let started = Instant::now();
    let comp = tlottie::Composition::parse(&json, &tlottie::Limits::default())
        .map_err(|e| format!("解析失败: {e}"))?;
    let parse_ms = started.elapsed().as_secs_f64() * 1000.0;
    let total = comp.frame_count();
    let mut pl = renderer(comp, size)?;
    let mut times = Vec::with_capacity(frames as usize);
    for index in 0..frames {
        let frame = (index % total) as f32 + pl.composition().in_point;
        let t = Instant::now();
        pl.render(frame).cli()?;
        times.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mean = times.iter().sum::<f64>() / times.len() as f64;
    let p95 = times[(times.len() * 95 / 100).min(times.len() - 1)];
    println!(
        "{input}: parse {parse_ms:.2}ms, {size}x{size} x{frames} frames: mean {mean:.3}ms p95 {p95:.3}ms -> {:.1} fps",
        1000.0 / mean
    );
    Ok(())
}

pub fn collect(paths: &[String]) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    for raw in paths {
        let path = Path::new(raw);
        if path.is_dir() {
            out.extend(collect_dir(path)?);
        } else if path.exists() {
            out.push(path.to_path_buf());
        } else {
            return Err(format!("路径不存在: {raw}"));
        }
    }
    Ok(out)
}

pub fn collect_dir(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("读取目录 {} 失败: {e}", dir.display()))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| {
            path.is_file()
                && matches!(
                    path.extension().and_then(|ext| ext.to_str()).map(str::to_ascii_lowercase).as_deref(),
                    Some("tgs") | Some("json")
                )
        })
        .collect();
    files.sort();
    Ok(files)
}

pub fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}
