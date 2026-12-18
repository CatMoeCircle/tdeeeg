# 第三方资源与许可声明

本仓库在实现 Telegram 桌面客户端时，使用了下列第三方库、字体、图标与算法参考。
本文件记录**来源、许可证与使用方式**；随仓库分发的二进制如需合规发布，请以本表为准逐项保留声明。
表中「未确认」表示上游没有单独的许可文件可查，**不要**自行补 SPDX 标识。

## 一、算法与代码移植（需要保留上游声明）

| 名称 | 权利人 / 仓库 | 许可证 | 在本仓库的位置 | 备注 |
|---|---|---|---|---|
| MediaPipe（LangID + `custom_ops/utils/utf`） | Google / [google-ai-edge/mediapipe](https://github.com/google-ai-edge/mediapipe) | `Apache-2.0` | `crates/langdetect`（`ops/`、`text.rs`、`unicode.rs`、`unicode_tables.rs`） | `NGramHash`、`KmeansEmbeddingLookup` 两个 TFLite 自定义算子的 Rust 重实现；UTF 分类表由 `runetypebody.h` 生成。 |
| Plan 9 `runetype`（Rob Pike / Ken Thompson） | Lucent Technologies（2002），现由 Plan 9 Foundation 维护 | 文件内 MIT 式 notice（非 LPL-1.02） | 同上（`unicode_tables.rs`） | MediaPipe 的 UTF 代码是**双重声明**文件：既要保留 Apache-2.0 头，也要保留 Lucent 原始 notice。 |
| tlottie / Lottie 格式 | dkaraush / [tlottie](https://github.com/dkaraush/tlottie)；格式 [airbnb/lottie-web](https://github.com/airbnb/lottie-web) | `MIT` | `Cargo.toml`（git 依赖，固定 rev `92df98dc`）、`crates/lottie-player` | Lottie / TGS 动画的 Rust 光栅化实现；本地 `lottie-player` 只封装缓存、播放控制与自动分辨率，不修改 tlottie 源码。 |
| Lucide 图标 | [lucide-icons/lucide](https://github.com/lucide-icons/lucide) | `ISC` | `src/data/lucide_data.rs`、`src/ui/components/lucide_data.rs`（生成物） | 路径数据由 `scripts/gen-lucide.mjs` 生成，需保留版权与许可声明。 |
| ldrs 加载动画 | Griffin Johnston / [GriffinJohnston/ldrs](https://github.com/GriffinJohnston/ldrs) | `MIT` | `src/ui/components/loaders.rs` | 6 种指示器的几何取自 `ldrs@1.1.9` 的 SVG path。 |
| qr-code-styling | [qr-code-styling](https://github.com/kozakdenys/qr-code-styling) | `MIT` | `src/ui/components/qr.rs` | 仅使用其 Rust crate 绘制圆角二维码。 |
| resvg | [linebender/resvg](https://github.com/linebender/resvg) | `MPL-2.0` | `Cargo.toml` | SVG 光栅化（图标渲染）。 |

## 二、字体与图标资源

| 名称 | 权利人 / 仓库 | 许可证 | 位置 | 备注 |
|---|---|---|---|---|
| `tgico.ttf` | [morethanwords/tweb](https://github.com/morethanwords/tweb) | 随仓库 `GPL-3.0` | `assets/fonts/tgico.ttf` | 仓库内没有针对该字体的独立许可文件。 |
| `Telegram.ttf` | Telegram Messenger | 随仓库 `GPL-3.0` | `assets/fonts/telegram.ttf` | 含 Telegram 商标图形；商标授权与代码许可相互独立。 |
| `apple.ttf`（彩色 emoji） | Apple | Apple | `assets/fonts/apple.ttf` | 从 Unigram 仓库中复制而来 |
| AI 供应商品牌图标 | 各平台自己（OpenAI / Anthropic / Google / DeepSeek / 阿里 / 月之暗面 / 智谱 / 腾讯 / MiniMax / 小米） | 各平台商标与品牌规范 | `assets/ai/*.svg`（`scripts/` 外不手绘，换图标 = 换文件） | 只用于标识对应供应商；商标授权与代码许可相互独立。 |
| 应用图标（logo） | 本仓库自有资源 | CC BY-NC 4.0 | `assets/app/icon-512.png`、`icon.ico`、`icon.icns` | 用 AI 生成，纯文本,没有使用第三方图片素材 |
| 平台磁贴 | Telegram 官方资源（具体出处未登记）；其中 `app-store`、`android-play` 是 Apple / Google 的平台商标 | 各权利人商标条款，随 Telegram 资源分发 | `assets/tg/platform/`（6 个文件） | 只用于标识交易平台；`fragment`、`paid-broadcast` 为 SVG（resvg 光栅化），其余为按像素无损转存的 PNG（仓库只有 PNG 解码器）。商标授权与代码许可相互独立。 |

## 三、Rust 依赖

运行期依赖的许可证以 `Cargo.lock` 对应版本的上游声明为准，主要条目：

| 依赖 | 版本 | 许可证 | 用途 / 备注 |
|---|---|---|---|
| `eframe` / `egui` / `egui_glow` | 0.38 | `MIT` / `Apache-2.0` | UI 绘制与呈现 |
| `serde` / `serde_json` | — | `MIT` / `Apache-2.0` | TDLib JSON 与设置持久化 |
| `image` | — | `MIT` / `Apache-2.0` | 位图解码 |
| `png` | — | `MIT` / `Apache-2.0` | PNG 解码（emoji 位图） |
| `fontdb` / `rustybuzz` / `ttf-parser` | — | `MIT` | 字体枚举、文本整形、字形校验 |
| `rodio` | — | `MIT` / `Apache-2.0` | 音频播放 |
| `phonenumber` | 9.0.x | `MIT` / `Apache-2.0` | 号码格式化；随 9.0.x 元数据发布 |
| `ureq` | — | `MIT` / `Apache-2.0` | HTTP 请求 |
| `webview2-com` | — | `MIT` | Mini App 的 WebView2 宿主 |
| `windows` | — | `MIT` / `Apache-2.0` | Win32 / DWM / 托盘 / 系统媒体控件 |
| `libloading` | — | `ISC` | tdjson 动态加载 |
| `wgpu` / `wgpu-core` / `wgpu-hal` / `naga` | 30.x | `MIT` / `Apache-2.0` | 仅桌面 HDR 视频独立呈现层 |
| `pollster` | 0.4 | `Apache-2.0` / `MIT` | wgpu 初始化 |
| `gpu-allocator` | 0.28 | `MIT` / `Apache-2.0` | `crates/vendor/gpu-allocator` 为上游副本：只收紧 windows 依赖版本范围以匹配 wgpu-hal 30.0.2 的 DX12 编译期类型，不改源码；上游许可文件随副本保留。 |
| `ffmpeg-sys-next` | 9.1 | `MIT`（绑定层）；链接的 FFmpeg 本体 `LGPL-2.1+` | 随包分发须保留 LGPL 声明与源码获取途径；构建参数见 `packaging/ffmpeg/build-android.sh` 的 `--disable-gpl --disable-version3`。Windows 共用包的 `avfilter` 内置 libass 用于 ASS/SSA 字幕，随包分发同样保留 LGPL 声明。 |

### 字幕渲染（libass）

- Windows / Android 用 libass（已验证）；Linux / macOS 用同一套 FFmpeg avfilter 内置 libass（ass 滤镜），为**理论接入、未在目标平台实际验证**。
- Linux / macOS 的 libass 以系统动态库（`libass.so` / Homebrew `libass.dylib`）链接，不随包分发（Linux `libass-dev`；macOS `brew install libass`），构建脚本需 `pkg-config`。
- 安卓包另含独立的 `libass.so`，随包分发（见下表）。

| 原生库 / 组件 | 版本 | 来源 | 许可证 |
|---|---|---|---|
| `libass.so`（安卓） | 0.5.1（运行时 API 0x1704000 / 0.17.x） | `io.github.peerless2012:ass`（Maven Central 的 libass-android 预构建；`packaging/android/fetch-libass.sh` 固定版本与 sha256 自动下载） | `ISC` |
| FreeType / FriBidi / HarfBuzz / Fontconfig / Expat / libunibreak | 随上表 AAR 静态链接 | 同上 | FreeType `FTL` 或 `GPLv2`（本产物按 FTL 分发）；FriBidi `LGPL-2.1-or-later`；HarfBuzz、Fontconfig、Expat `MIT`；libunibreak `zlib` |

> 安卓 `libass.so` 的 NEEDED 仅系统 libz / libm / libdl / libc；源码获取：<https://github.com/libass/libass>、<https://github.com/peerless2012/libass-cmake> 及各依赖上游仓库。AAR 仅作为预构建分发载体。

## 四、维护约定

1. 新增第三方代码、字体或图标时，同时更新本表，**不要**只在源码注释里写来源。
2. 生成物（`lucide_data.rs`、`tgico_data.rs`、`profile_rating.rs`、`td_api.d.rs`）的头部注释只保留
   「生成器 + 许可证 + 指向本文件」，具体条款以本表为准。
3. 上游许可证变更（例如 Plan 9 统一到 MIT）需要复核本表与对应文件头。
