# lottie-player

tlottie 播放运行时：渲染数据缓存、自动分辨率、全局帧率/分辨率上限、定帧播放、正放/倒放、
指定帧、停止帧、循环/单次、手动步进、单帧显示。供 tdeeeg（后续接入）与
`tools/tgs-render` 复用；只依赖 tlottie + flate2，无 UI 依赖。

## 快速开始

```rust
use std::sync::{Arc, Mutex};
use lottie_player::{AnimCache, GlobalLimits, Player};

// 全局配置：60fps 上限、512px 上限、64 MiB 帧缓存（所有播放器共享）
let cache = Arc::new(Mutex::new(AnimCache::new(
    GlobalLimits { max_fps: 60, max_size: 512 },
    64 * 1024 * 1024,
)));

// 载入 .tgs / .json（同内容自动去重，key = 解压后 JSON 的 FNV-1a）
let source = cache.lock().unwrap().load(&tgs_bytes)?;

let mut player = Player::new(Arc::clone(&cache), source);
// 控件逻辑尺寸 + DPI：自动选 8px 网格分辨率并受全局最大分辨率限制
player.set_display(widget_w, widget_h, pixels_per_point);

player.play();
// 每帧（egui 里在 update 中）：
let tick = player.advance(dt);          // 定帧推进，受有效帧率节流
if tick.changed {
    let frame = player.render()?;       // 命中缓存则零渲染
    let rgba = frame.to_rgba_premultiplied8();
    // texture.set(...) —— egui 可直接转 ColorImage::from_rgba_premultiplied
}
```

## API 一览

| 需求 | API |
|---|---|
| 渲染数据缓存 | `AnimCache::load`（解析结果按内容去重）、`AnimCache::frame`（帧缓存，字节预算 LRU）、`stats()` |
| 单帧出图（无播放状态） | `FrameRenderer::new/render/pixels/to_rgba8/composite`；`render_frame_pixels`（可开 alpha_only / 抗锯齿） |
| 预渲染 | `Player::prewarm()`（整片，受预算限制）、`Player::prefetch(ahead)`（按播放方向预取） |
| 自缩放分辨率 | `Player::set_display(w, h, scale)` / `set_scale` / `set_resolution`；`resolution()` |
| 全局最大帧率/分辨率 | `GlobalLimits { max_fps, max_size }` + `AnimCache::set_limits`（播放器实时读取） |
| 正常定帧播放 | `Player::play` + `advance(dt)` / `advance_ms` -> `Tick { changed, frame, finished, stopped }` |
| 指定帧播放 | `play_from(frame)` / `play_reverse_from(frame)` / `play_range(from, to)` / `seek(frame)` |
| 停止帧 | `set_stop_frame(Some(frame))`（正放/倒放都精确停在目标帧，即使该帧被丢帧节流） |
| 倒放 | `set_reversed(bool)` / `play_reverse()` / `play_reverse_from(frame)` |
| 只显示单帧 | `set_single_frame_mode(true)` + `render()`；或 `show_single_frame(frame)`；`render_frame(frame)` 不改变播放状态 |
| 手动步进 | `step(delta)`（帧级，循环模式环绕） |
| 循环/单次 | `set_looping(bool)` |
| 倍速 | `set_speed(0.05..=8.0)` |
| 暂停/继续 | `pause()` / `stop()` / `toggle()` / `is_playing()` |

## 播放语义

- **定帧**：显示帧是源帧的整数帧号（0 起），不做插值；`position` 按源帧率实时推进，
  有效帧率 = min(源帧率, 全局 max_fps, 播放器 max_fps)，超出的更新被丢弃但总时长不变。
- **节流**：用累积时间除以有效帧间隔，保证 60fps 时钟下 24fps 上限长期平均仍是 24 帧/秒。
- **停止帧**：在位置层面判断是否越过目标帧，即使显示刷新率跳帧，也会精确停在停止帧。
- **循环**：默认循环；`set_looping(false)` 时到末帧触发 `Tick.finished`。
- **单帧显示**：单帧模式下时钟推进不产生更新；`play()` 会自动关闭单帧模式。
- **缓存**：帧缓存按 (内容 key, 分辨率, 帧号) 命中；分辨率变化会产生新 key（旧尺寸仍可复用，
  由 LRU 按字节预算淘汰）。渲染器（tlottie scratch）最多复用 8 个。
- **线程**：tlottie 单线程同步渲染，`AnimCache` / `Player` 按单线程使用（egui 主线程）；
  `FrameRef` 可克隆/跨线程传递。

## 验证

- `cargo test --release`：17 个单元测试（播放时序、帧率上限、倒放、停止帧、单帧、缓存命中/
  淘汰/预渲染、自动分辨率、全局限制、内容去重，以及 FrameRenderer 与一次性渲染像素一致、合成不透明）。
- 真实素材集成测试：`tools/tgs-render play`（见 `shots/tgs-render/PLAYER.md`）。
