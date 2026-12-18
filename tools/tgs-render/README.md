# tgs-render

tlottie 原生（Rust）渲染测试工具：验证 [tlottie](https://github.com/dkaraush/tlottie) 对
Lottie JSON 与 Telegram TGS（gzip 后的 Lottie）动画的解析、逐帧渲染、透明通道与批量渲染表现。

独立于 tdeeeg 主工程的 workspace（自带 `[workspace]`），不会把 tlottie / png / gif
带进客户端依赖。

解码、单帧光栅化、播放运行时全部来自 `crates/lottie-player`（仓库里只有这一份实现）；
本工具只保留 CLI 参数解析与 PNG / GIF / 拼图打包。

## 构建

```bash
cd tools/tgs-render
cargo build --release
# 首次需要拉取 tlottie（git 依赖，固定提交 92df98d）
# 网络走 libgit2 超时时改用 git 命令行：
CARGO_NET_GIT_FETCH_WITH_CLI=true cargo build --release
```

## 用法

```bash
BIN=./target/release/tgs-render
# 素材目录（示例使用其中的 party.tgs）
ANIM=/path/to/animations

# 1. 解析元数据（支持 .tgs / .json，目录递归一层）
$BIN info "$ANIM"

# 2. 单帧渲染（直通 alpha 的 PNG）
$BIN render "$ANIM/party.tgs" out.png --size 512 --frame 60

# 3. 采样拼图（棋盘格背景，验证透明区域与画面变化）
$BIN sheet "$ANIM/party.tgs" sheet.png --size 256 --tiles 12 --cols 6

# 4. 动画 GIF 预览
$BIN gif "$ANIM/party.tgs" party.gif --size 192 --fps 20

# 5. 批量渲染 + 报告（推荐；输出 overview/sheets/gifs/json/summary.json/REPORT.md）
$BIN batch "$ANIM" --out ../../../shots/tgs-render --size 256 --tiles 12 --cols 6 --fps 20

# 6. 帧耗时基准
$BIN bench "$ANIM/party.tgs" --size 320 --frames 120

# 7. 播放运行时集成测试（lottie-player：缓存 / 自动分辨率 / 定帧 / 倒放 / 停止帧 / 单帧）
$BIN play "$ANIM" --display 256 --scale 1 --max-fps 60 --seconds 1
$BIN play "$ANIM" --seconds 1 --reverse
$BIN play "$ANIM" --seconds 2 --stop-frame 40
$BIN play "$ANIM" --max-fps 24 --seconds 1
$BIN play "$ANIM" --display 128 --single-frame 30
$BIN play "$ANIM" --display 192 --max-fps 30 --seconds 1 --prewarm
$BIN play "$ANIM" --display 180 --scale 2 --seconds 1
$BIN play "$ANIM" --display 300 --scale 2 --max-size 512 --max-fps 30 --seconds 1
$BIN play "$ANIM" --seconds 6   # 循环缓存命中
```

## play 会测什么

基于 `crates/lottie-player`（渲染缓存 + 自动分辨率 + 全局帧率/分辨率上限 + 定帧/倒放/停止帧/
单帧 API）。每个场景对目录下所有 TGS 各跑一次，校验：

| 检查项 | 含义 |
|---|---|
| 帧序 | 正放严格递增（循环允许末帧回绕），倒放严格递减 |
| 帧率上限 | 有效帧率 = min(源帧率, 全局 max_fps)；24fps 上限时 1s 恰好 24 次更新 |
| 停止帧 | 即使帧率节流导致跳帧，也精确停在目标帧并暂停 |
| 单帧 | 时钟推进 60 次画面不变化，尺寸等于当前自动分辨率 |
| 自动分辨率 | display*scale 吸附 8px 网格并夹取到全局 max_size |
| 缓存 | 预渲染后播放零额外渲染；循环第二遍命中率 50%-80% |
| 预渲染 | `--prewarm` 整片预渲染（受 64MiB 预算限制） |

## batch 会测什么

| 检查项 | 含义 |
|---|---|
| 解析 / 解压耗时 | gzip 解压 + tlottie JSON 解析（含 512x512、73+ 帧的真实 Telegram 素材） |
| 全帧渲染 | 每个动画渲染完整可播放区间，统计总耗时、均帧、P95、等效 FPS |
| 透明度 | alpha > 8 的像素覆盖率、空白帧数、alpha 包围盒 |
| 确定性 | 同一帧重复渲染像素逐位一致 |
| JSON 往返 | tgs 解压出的 .json 落盘重新解析渲染，与 .tgs 路径像素一致 |
| alpha-only | alpha_only 渲染的 alpha 通道与普通渲染一致 |
| 视觉产物 | 每个动画 12 帧拼图 + GIF，批量总览图 |

## 输出目录

batch 的输出全部落在 `--out` 目录（仓库里建议用 `shots/tgs-render`，shots 不入库）：

```
overview.png          # 每个动画首帧的总览图
sheets/<name>.png     # 单动画 12 帧拼图（棋盘格背景）
gifs/<name>.gif       # 单动画预览 GIF
json/<name>.json      # 解压出的 Lottie JSON（JSON 往返测试产物）
summary.json          # 结构化指标
REPORT.md             # 人读报告
```

## 备注

- tlottie 输出的是 **预乘** RGBA（u32 0xAABBGGRR，小端内存字节序 RGBA）；本工具负责反预乘写 PNG。
- 渲染尺寸从 512x512 画布缩放，tlottie 按目标尺寸重新光栅化（不是位图缩放）。
