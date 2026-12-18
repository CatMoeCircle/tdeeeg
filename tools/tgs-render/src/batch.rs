//! 批量渲染：逐文件全帧渲染、指标统计、拼图/GIF、对照测试与报告。

use std::collections::HashSet;
use std::fmt::Write as FmtWrite;
use std::fs;
use std::path::Path;
use std::time::Instant;

use serde_json::{json, Value};
use tlottie::{Composition, Limits};

use crate::{decode, gifio, pngio, render_pixels, renderer, sheet, CliResult};

pub struct Opts {
    pub size: u32,
    pub tiles: usize,
    pub cols: usize,
    pub gif_fps: u32,
    pub gif: bool,
}

/// 在可播放区间内均匀取 count 个帧号（含首尾）。
pub fn tile_indices(frames: u32, count: usize) -> Vec<u32> {
    if frames == 0 || count == 0 {
        return Vec::new();
    }
    if count == 1 || frames == 1 {
        return vec![0];
    }
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        let ratio = index as f64 / (count as f64 - 1.0);
        let frame = (ratio * (frames as f64 - 1.0)).round() as u32;
        out.push(frame.min(frames - 1));
    }
    out.dedup();
    out
}

pub fn run(input: &Path, out: &Path, opts: &Opts) -> Result<(), String> {
    let files = crate::collect_dir(input)?;
    if files.is_empty() {
        return Err(format!("{} 下没有 .tgs/.json 文件", input.display()));
    }
    for sub in ["sheets", "gifs", "json"] {
        fs::create_dir_all(out.join(sub)).map_err(|e| format!("创建输出目录失败: {e}"))?;
    }

    let mut reports: Vec<Value> = Vec::new();
    let mut overview: Vec<Vec<u8>> = Vec::new();
    let mut failures = 0usize;
    let mut total_frames = 0u64;
    let mut total_render_ms = 0.0f64;

    for path in &files {
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "unnamed".into());
        match process(path, &name, out, opts) {
            Ok((report, first_tile)) => {
                total_frames += report.get("frames").and_then(Value::as_u64).unwrap_or(0);
                total_render_ms += report
                    .get("total_render_ms")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                if let Some(tile) = first_tile {
                    overview.push(tile);
                }
                reports.push(report);
            }
            Err(err) => {
                failures += 1;
                eprintln!("[FAIL] {name}: {err}");
                reports.push(json!({"file": name, "error": err}));
            }
        }
    }

    if !overview.is_empty() {
        let (width, height, rgba) = sheet::make_sheet(&overview, opts.size, opts.cols, sheet::GAP);
        pngio::write_rgba(&out.join("overview.png"), width, height, &rgba)?;
    }
    write_reports(out, opts, &reports, files.len(), total_frames, total_render_ms)?;

    if failures > 0 {
        Err(format!("{failures}/{} 个动画渲染失败", files.len()))
    } else {
        Ok(())
    }
}

fn process(
    path: &Path,
    name: &str,
    out: &Path,
    opts: &Opts,
) -> Result<(Value, Option<Vec<u8>>), String> {
    let bytes = fs::read(path).map_err(|e| format!("读取失败: {e}"))?;
    let started = Instant::now();
    let (json_bytes, is_tgs) = decode(&bytes)?;
    let decompress_ms = started.elapsed().as_secs_f64() * 1000.0;

    let doc: Value =
        serde_json::from_slice(&json_bytes).map_err(|e| format!("JSON 无效: {e}"))?;
    let layers = doc
        .get("layers")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);

    let started = Instant::now();
    let comp = Composition::parse(&json_bytes, &Limits::default())
        .map_err(|e| format!("tlottie 解析失败: {e}"))?;
    let parse_ms = started.elapsed().as_secs_f64() * 1000.0;

    let width = comp.width;
    let height = comp.height;
    let fps = comp.frame_rate;
    let in_point = comp.in_point;
    let out_point = comp.out_point;
    let frames = comp.frame_count();

    let mut pl = renderer(comp, opts.size)?;
    let mid = frames / 2;
    let targets = tile_indices(frames, opts.tiles);
    let target_set: HashSet<u32> = targets.iter().copied().collect();

    let mut times: Vec<f64> = Vec::with_capacity(frames as usize);
    let mut tiles: Vec<Vec<u8>> = Vec::with_capacity(targets.len());
    let mut covered_sum = 0u64;
    let mut covered_max = 0usize;
    let mut blank = 0u32;
    let mut union: Option<(u32, u32, u32, u32)> = None;
    let mut mid_pixels: Vec<u32> = Vec::new();
    let mut first_frame_ms = 0.0;

    for index in 0..frames {
        let frame = in_point + index as f32;
        let started = Instant::now();
        pl.render(frame).cli()?;
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        if index == 0 {
            first_frame_ms = elapsed;
        }
        times.push(elapsed);

        let pixels = pl.pixels();
        let covered = pixels.iter().filter(|p| (**p >> 24) > 8).count();
        covered_sum += covered as u64;
        covered_max = covered_max.max(covered);
        if covered == 0 {
            blank += 1;
        }
        if let Some(bb) = bbox(pixels, opts.size) {
            union = Some(match union {
                None => bb,
                Some(current) => (
                    current.0.min(bb.0),
                    current.1.min(bb.1),
                    current.2.max(bb.2),
                    current.3.max(bb.3),
                ),
            });
        }
        if index == mid {
            mid_pixels = pixels.to_vec();
        }
        if target_set.contains(&index) {
            tiles.push(pl.to_rgba8());
        }
    }

    let mid_frame = in_point + mid as f32;
    let deterministic = if mid_pixels.is_empty() {
        false
    } else {
        pl.render(mid_frame).cli()?;
        pl.pixels() == mid_pixels.as_slice()
    };

    let normal = render_pixels(&json_bytes, 96, mid_frame, false, true)?;
    let alpha_only = render_pixels(&json_bytes, 96, mid_frame, true, true)?;
    let alpha_match = normal
        .iter()
        .zip(alpha_only.iter())
        .all(|(a, b)| (a >> 24) == (b >> 24));

    let json_path = out.join("json").join(format!("{name}.json"));
    fs::write(&json_path, &json_bytes).map_err(|e| format!("写 JSON 失败: {e}"))?;
    let json_comp = Composition::parse(&json_bytes, &Limits::default())
        .map_err(|e| format!("JSON 重新解析失败: {e}"))?;
    let mut json_player = renderer(json_comp, opts.size)?;
    json_player.render(mid_frame).cli()?;
    let json_match = !mid_pixels.is_empty() && json_player.pixels() == mid_pixels.as_slice();

    let sheet_path = out.join("sheets").join(format!("{name}.png"));
    let (sheet_w, sheet_h, sheet_rgba) = sheet::make_sheet(&tiles, opts.size, opts.cols, sheet::GAP);
    pngio::write_rgba(&sheet_path, sheet_w, sheet_h, &sheet_rgba)?;

    let mut gif_written = false;
    let mut gif_error: Option<String> = None;
    if opts.gif {
        match write_gif(&json_bytes, fps, frames, in_point, opts, &out.join("gifs").join(format!("{name}.gif"))) {
            Ok(()) => gif_written = true,
            Err(err) => gif_error = Some(err),
        }
    }

    let total_render_ms: f64 = times.iter().sum();
    let mean_frame_ms = total_render_ms / times.len().max(1) as f64;
    let mut sorted = times.clone();
    sorted.sort_by(f64::total_cmp);
    let p95 = sorted[(sorted.len() * 95 / 100).min(sorted.len().saturating_sub(1))];
    let pixels_per_frame = (opts.size as u64 * opts.size as u64).max(1) as f64;
    let coverage_mean = covered_sum as f64 / (frames.max(1) as f64) / pixels_per_frame * 100.0;
    let coverage_max = covered_max as f64 / pixels_per_frame * 100.0;

    let report = json!({
        "file": name,
        "kind": if is_tgs { "tgs" } else { "json" },
        "bytes": bytes.len(),
        "json_bytes": json_bytes.len(),
        "layers": layers,
        "width": width,
        "height": height,
        "fps": fps,
        "in_point": in_point,
        "out_point": out_point,
        "frames": frames,
        "decompress_ms": decompress_ms,
        "parse_ms": parse_ms,
        "first_frame_ms": first_frame_ms,
        "total_render_ms": total_render_ms,
        "mean_frame_ms": mean_frame_ms,
        "p95_frame_ms": p95,
        "render_fps": if mean_frame_ms > 0.0 { 1000.0 / mean_frame_ms } else { 0.0 },
        "coverage_mean_pct": coverage_mean,
        "coverage_max_pct": coverage_max,
        "blank_frames": blank,
        "alpha_bbox": union.map(|bb| json!([bb.0, bb.1, bb.2, bb.3])),
        "deterministic": deterministic,
        "alpha_only_alpha_match": alpha_match,
        "json_roundtrip_match": json_match,
        "sheet": format!("sheets/{name}.png"),
        "gif": if gif_written { json!(format!("gifs/{name}.gif")) } else { Value::Null },
        "gif_error": gif_error,
    });

    Ok((report, tiles.get(tiles.len() / 2).cloned()))
}

fn write_gif(
    json: &[u8],
    source_fps: f32,
    frames: u32,
    in_point: f32,
    opts: &Opts,
    path: &Path,
) -> Result<(), String> {
    let size = 192.min(opts.size).max(32);
    let fps = if source_fps > 0.0 { source_fps } else { 60.0 };
    let step = ((fps / opts.gif_fps as f32).round() as u32).max(1);
    let delay = ((100.0 * step as f32) / fps).round().clamp(2.0, 100.0) as u16;
    let comp = Composition::parse(json, &Limits::default())
        .map_err(|e| format!("GIF 重新解析失败: {e}"))?;
    let mut pl = renderer(comp, size)?;
    let mut images = Vec::new();
    let mut index = 0u32;
    while index < frames {
        pl.render(in_point + index as f32).cli()?;
        images.push(pl.composite([30, 32, 36]));
        index += step;
    }
    gifio::write_gif(path, size, &images, delay)
}

fn bbox(pixels: &[u32], size: u32) -> Option<(u32, u32, u32, u32)> {
    let mut min_x = size;
    let mut min_y = size;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut any = false;
    for y in 0..size {
        for x in 0..size {
            let pixel = pixels[(y * size + x) as usize];
            if (pixel >> 24) > 8 {
                any = true;
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    if any {
        Some((min_x, min_y, max_x, max_y))
    } else {
        None
    }
}

fn write_reports(
    out: &Path,
    opts: &Opts,
    reports: &[Value],
    file_count: usize,
    total_frames: u64,
    total_render_ms: f64,
) -> Result<(), String> {
    let engine = "tlottie 1.0.6 (git 92df98d)";
    let summary = json!({
        "engine": engine,
        "platform": format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
        "options": {
            "size": opts.size,
            "tiles": opts.tiles,
            "cols": opts.cols,
            "gif": opts.gif,
            "gif_fps": opts.gif_fps,
        },
        "files": reports,
        "totals": {
            "animations": file_count,
            "ok": reports.iter().filter(|r| r.get("error").is_none()).count(),
            "frames": total_frames,
            "render_ms": total_render_ms,
        },
    });
    fs::write(
        out.join("summary.json"),
        serde_json::to_string_pretty(&summary).map_err(|e| format!("序列化报告失败: {e}"))?,
    )
    .map_err(|e| format!("写 summary.json 失败: {e}"))?;

    let ok = reports.iter().filter(|r| r.get("error").is_none()).count();
    let mut md = String::new();
    let _ = writeln!(md, "# tlottie / TGS 批量渲染测试报告\n");
    let _ = writeln!(md, "- 引擎: {engine}");
    let _ = writeln!(md, "- 平台: {}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let _ = writeln!(
        md,
        "- 画布: {}x{}，每个动画渲染全部帧；采样 {} 帧拼图（{} 列）",
        opts.size, opts.size, opts.tiles, opts.cols
    );
    let _ = writeln!(
        md,
        "- GIF: {}（{} fps 预览，192px）",
        if opts.gif { "开启" } else { "关闭" },
        opts.gif_fps
    );
    let _ = writeln!(
        md,
        "- 结果: {ok}/{file_count} 通过，共 {total_frames} 帧，累计渲染 {:.1} ms\n",
        total_render_ms
    );
    let _ = writeln!(
        md,
        "| 文件 | 尺寸 | 帧数 | 图层 | 解压 ms | 解析 ms | 总渲染 ms | 均帧 ms | P95 ms | 覆盖率 | 空白帧 | 确定性 | JSON 往返 | GIF |"
    );
    let _ = writeln!(
        md,
        "|---|---|---|---|---|---|---|---|---|---|---|---|---|---|"
    );
    for report in reports {
        if let Some(error) = report.get("error").and_then(Value::as_str) {
            let name = report.get("file").and_then(Value::as_str).unwrap_or("?");
            let _ = writeln!(md, "| {name} | - | - | - | - | - | - | - | - | - | - | - | - | 失败: {error} |");
            continue;
        }
        let name = report.get("file").and_then(Value::as_str).unwrap_or("?");
        let width = report.get("width").and_then(Value::as_u64).unwrap_or(0);
        let height = report.get("height").and_then(Value::as_u64).unwrap_or(0);
        let frames = report.get("frames").and_then(Value::as_u64).unwrap_or(0);
        let layers = report.get("layers").and_then(Value::as_u64).unwrap_or(0);
        let decompress = report.get("decompress_ms").and_then(Value::as_f64).unwrap_or(0.0);
        let parse = report.get("parse_ms").and_then(Value::as_f64).unwrap_or(0.0);
        let total = report.get("total_render_ms").and_then(Value::as_f64).unwrap_or(0.0);
        let mean = report.get("mean_frame_ms").and_then(Value::as_f64).unwrap_or(0.0);
        let p95 = report.get("p95_frame_ms").and_then(Value::as_f64).unwrap_or(0.0);
        let coverage = report
            .get("coverage_mean_pct")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let blank = report.get("blank_frames").and_then(Value::as_u64).unwrap_or(0);
        let deterministic = report.get("deterministic").and_then(Value::as_bool).unwrap_or(false);
        let json_match = report
            .get("json_roundtrip_match")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let gif = report.get("gif").and_then(Value::as_str).is_some();
        let _ = writeln!(
            md,
            "| {name} | {width}x{height} | {frames} | {layers} | {decompress:.2} | {parse:.2} | {total:.1} | {mean:.2} | {p95:.2} | {coverage:.1}% | {blank} | {} | {} | {} |",
            if deterministic { "是" } else { "否" },
            if json_match { "一致" } else { "不一致" },
            if gif { "有" } else { "-" }
        );
    }
    let _ = writeln!(md, "\n## 判读说明\n");
    let _ = writeln!(md, "- 确定性：同一帧重复渲染，像素逐位一致；");
    let _ = writeln!(md, "- JSON 往返：把 .tgs 解压出的 Lottie JSON 落盘后重新解析渲染，与直接渲染 .tgs 的像素一致；");
    let _ = writeln!(md, "- alpha-only：以 alpha_only 模式渲染，alpha 通道与普通渲染一致（颜色通道按设计为 0）；");
    let _ = writeln!(md, "- 覆盖率：alpha > 8 的像素占比；空白帧为整帧透明的帧数。");
    fs::write(out.join("REPORT.md"), md).map_err(|e| format!("写 REPORT.md 失败: {e}"))?;
    Ok(())
}
