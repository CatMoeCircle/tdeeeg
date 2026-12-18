# AGENTS.md

给 AI coding agent 的工作规则（项目：tdeeeg 的 egui 原生客户端）。
**先读 §0 的规则体系，再按任务跳转**：改代码 → §5；改界面 → §6 / §8；调试验收 → §9；发布 → §10；写文档 → §11。

## 0. 规则体系

**优先级**：§11 硬性规则（H*）> §8 交互红线（V*）> 其余约定（§1–§7、§9–§10）。冲突时取更严格的一条。

**单一出处**：一条规则只在一个小节里定义，别处只写编号（「见 V5」），**禁止复述**。历史上同一件事在三处各写一遍、措辞各自漂移，就是这次要清理的「冲突」。

**索引**：
- 硬性：H1 改本文件需授权 · H2 禁止抑制告警 · H3 demo 使用边界 · H4 修复留证据 · H5 写 docs/changes · H6 架构同步 §2 · H7 未验证要标注 · H8 开发者选项只在 debug · H9 开发者文案不接翻译键 · H10 调试开关走设置不走环境变量 · H11 clone 不是借用检查的解 · H12 生产代码禁 unwrap · H13 没跑不许说通过 · H14 文案最小化优先于补键
- 红线：V1 入口=权限 · V2 按钮做自己的事 · V3 动作必有反馈 · V4 翻译走官方 · V5 弹窗只有一种画法 · V6 圆角 hover · V7 先找实现再动手 · V8 视觉改动截图对比 · V9 页面不放说明条 · V10 界面先自解释，文案最小化

## 1. 项目定位

tdeeeg（Telegram 桌面客户端）的 **Rust + egui 版**：eframe/egui 直接绘制界面，TDLib 提供 Telegram 协议。
旧的 Tauri+Vue 版保留在同一仓库的 `tauri2` 分支（`main` 只有 egui 原生版），两边代码互不引用。

| 层 | 技术 |
|---|---|
| UI | eframe / egui 0.38（glow 渲染） |
| 协议 | TDLib via tdjson FFI（`libloading` 动态加载）+ `src/tdlib/api` 类型层（`assets/td_api.tl` → `src/bin/gen-td-api.rs`） |
| 字体 | fontdb 枚举系统字体 + ttf-parser 校验字形 + egui 系统字体 provider 逐字兜底 + rustybuzz（国旗连字） |
| 窗口 | 无边框 + Win11 原生标题栏按钮（`src/window.rs` 接管 WM_NCHITTEST）+ Win10/11 云母/亚克力（`windows` crate / DWM） |
| 媒体 | 视频与流：FFmpeg 9.1 进程内解码（`ffmpeg-sys-next`，`src/media`；Windows 随 exe 的共享 DLL，Linux / macOS / Android 静态链接；硬解 Windows D3D11VA / Android MediaCodec 直出）；视频壁纸兜底与 WebM 贴纸 alpha 也走进程内 FFmpeg；音乐：rodio |
| 贴纸 | `crates/lottie-player`（纯 Rust CPU 光栅化 → egui 纹理） |
| 双进程 | feature `dual-process`：UI 进程 + `tdeeeg-core`（`crates/tdeeeg-ipc` 控制面、`crates/tdeeeg-shm` 数据面） |

## 2. 仓库结构

只列**入口级**位置，细节看目录本身。改结构时同步更新本节（H6）。

| 路径 | 职责 |
|---|---|
| `src/main.rs` / `src/lib.rs` | 进程入口（eframe 启动、无边框视口）；lib 导出全部模块 |
| `src/app.rs` + `src/app/` | 业务状态与分发：TDLib、授权、会话、消息、资料、设置动作。**不画 UI**（见 §5.1） |
| `src/ui/` | egui 绘制层，四级拆分（见下表） |
| `src/data/` | 框架无关数据：图标 path、设置页路由、文案反查表、登录与分组标签常量 |
| `src/tdlib/` | tdjson FFI、请求队列与优先级、下载与文件流、trace；`api/` 是 `td_api.tl` 生成的类型层 |
| `src/store/` | TDLib JSON → 视图模型、`ChatStore`、`profile` 资料模型、`mock`（仅 demo/test） |
| `src/ai/` | AI 供应商（OpenAI/Anthropic）、引擎、工具调用、takeover |
| `src/settings/` | `Settings` 单一状态源（`mod.rs` + 按页拆分的子结构）与 `persist.rs` |
| `src/i18n.rs` | 本地化入口（`tr` / `tr_own` / `web`），语言包优先级见 §7.3 |
| `src/theme.rs` | 颜色 / 字体 / 主题基线（只提供函数，见 §6.1） |
| `src/window.rs` | HWND、云母 / 亚克力、原生标题栏按钮 hit-test、拖动、四边缩放 |
| `src/paths.rs` | 数据目录、原生依赖查找（`native_file`） |
| `src/assets.rs` | 运行时资源（`assets/`）读取与缓存：`bytes` / `text`；桌面按 `<exe>/assets`、Android 按 APK 的 `AAssetManager`（见 §6.9） |
| `src/pacing.rs` | 帧节奏：按显示器刷新率换算「一个显示帧」（egui 0.38 `monitor_refresh_rate`），全项目 repaint 间隔的唯一出处 |
| `src/media/` | 播放适配（FFmpeg 解码与时钟 `ffmpeg_player.rs`、RangeServer、Android MediaCodec Surface 直出 `android_surface.rs`），以 `tdlib::media` 挂载 |
| `src/miniapp/` | Mini App 宿主（策略 / 生命周期 / SDK 桥；平台 WebView 走 trait，Windows = WebView2） |
| `src/ipc/` | 双进程控制面（仅 `dual-process` 编译） |
| `src/translate/` | 翻译门控与语言识别 |
| `src/accounts.rs` / `src/instance.rs` / `src/system_proxy.rs` / `src/phone.rs` | 多账户注册表、单实例、系统代理、号码格式化 |
| `crates/` | `lottie-player`、`langdetect`、`tdeeeg-ipc`、`tdeeeg-shm`（后两者是独立 workspace） |
| `packaging/` | 三平台打包脚本，布局见 `packaging/README.md` |
| `scripts/` | 截图 / 点击 / 滚轮、egui-mcp 启动、图标生成器、lint 抑制扫描、语言包抓取 |
| `tests/ipc_smoke.rs` | 双进程跨进程冒烟（`--features dual-process`） |
| `docs/` | 内部文档与改动历史，**不入库**（写作规则见 `docs/README.md`） |
| `tools/tgs-render` | 离线 TGS 渲染验证工具 |

`src/ui/` 四层（与前端目录习惯一致）：

| 目录 | 内容 |
|---|---|
| `components/` | 可复用控件与绘制基元（widgets / settings_kit / icons / toast / emoji / sticker / qr / loaders / folder_bar …），不依赖页面 |
| `layout/` | 窗口壳层：title_bar / side_nav / shell / splash / frost / backdrop / 视频壁纸 |
| `overlays/` | 前景层：p0 弹窗、下载管理器、媒体查看器、表情面板、账户菜单、故事查看器 |
| `pages/` | 页面级 UI：message / chat_list / profile / settings_* / login_* / miniapp / music_player |

## 3. 命令

```bash
cargo build                     # 默认 = TDLib 正式客户端
cargo run                       # 真实数据；build.rs 从 .env 注入凭据、把 tdjson 铺到 target/<profile>/bin/、把 assets/ 铺到 target/<profile>/assets/
cargo run --release             # 性能 / 发布验收

cargo demo                      # = cargo run --features demo，示例数据（边界见 §4）
cargo build --features demo,inspection    # 样式截图（demo + MCP 调试桥）

cargo build --features inspection         # TDLib 环境 + egui_inspection 调试桥
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/egui-mcp-app.ps1
# 之后 attach → widget_tree / screenshot → click / type_text / press_key / scroll / drag

cargo test                                # 库单测（含字体自动发现）
cargo test --features dual-process --lib
cargo test --features dual-process --test ipc_smoke
cargo test --manifest-path crates/tdeeeg-ipc/Cargo.toml
cargo test --manifest-path crates/tdeeeg-shm/Cargo.toml

bash scripts/check-lint-suppressions.sh --changed   # 提交前（H2）
cargo check --all-targets                           # 与 CI 一致（.github/workflows/ci.yml）
```

- 凭据在根目录 `.env`（`TG_API_ID` / `TG_API_HASH`，已 gitignore）；缺失时 build.rs 只告警，登录设置里可补。
- 改完 Rust 先 touch 再编译（见 §5.6），否则跑的是旧二进制。
- 打包走 `packaging/` 下的三个脚本（见 §10）。

## 4. 数据源与环境（唯一出处）

- **编译期二选一**：默认构建永远走 TDLib 真实数据；只有 `cargo demo`（`--features demo`）才编译 `src/store/mock.rs`。运行时**没有**切换数据源的环境变量。
- **demo 使用边界（H3）**：demo 只用于**界面样式截图**（新增或改版页面都可以）。验证数据、交互、回归、性能、发布，一律用 TDLib 构建（`cargo run` / `cargo build --features inspection`）；禁止 demo / 示例数据注入，也不许拿 demo 单测当性能结论。
- `store::mock` 的模块与调用点由 `#[cfg(any(feature = "demo", test))]` / `#[cfg(feature = "demo")]` 隔离，release 二进制里没有虚构会话。
- demo 构建启动会故意停 ~2.8s 开屏（`DEMO_SPLASH`）；`TD_VIEW=...` 直达页面时不插开屏。demo 用独立数据目录 `run-data-demo/`，语言包不共享：截语言页前先 `python scripts/fetch-langpack.py --out run-data-demo/langpack`。
- **数据目录便携**：开发构建 `run-data/`，发布构建 `<exe>/data`。exe 目录不可写时降级到 `%APPDATA%/tdeeeg`。自定义位置写 exe 同级 `tdeeeg-data-location.txt`（demo 是 `-demo` 后缀），由登录设置 / 数据与存储页修改，重启生效。**不要新增数据目录环境变量。**
- **单实例**：同一数据目录只允许一个 UI 实例（`src/instance.rs`，进程锁 + 激活转发），第二次启动不会拉起第二套 core / TDLib。迁移期也不能让新旧两个客户端同时读同一个 TDLib 目录。
- 真实链路：`loadChats`（主 + 归档）/ `getMe` / `getContacts` / `getChatHistory` / `sendMessage`；未读、置顶、在线、归档都靠 TDLib update 更新。

## 5. 代码规则

### 5.1 分层与动作契约

- `src/ui/**` 只负责绘制，向 App 返回 `*Action`；`src/app/**` 只做状态、TDLib 调用与动作分发，**不直接画 UI**。判定：
  `grep -nE '(ui\.(painter|add|label|button|add_space|allocate_)|painter\(\)|egui::Frame|Sense::|RichText)' src/app` 的输出必须为空。
- 新增界面：先写 `XData<'a>`（只读快照）+ `XAction` + `XState`，再在 App 里 `show()` → `handle_x_action()`。契约与范例见 `docs/ui-action-contract.md`。

### 5.2 状态与持久化

- 设置只有一个来源：`src/settings/` 的 `Settings`；设置页只改自己的子结构，不得各存一份。
- 持久化走 `src/settings/persist.rs` → `<数据目录>/settings.json`（防抖保存 + 退出兜底）；AI API Key、两步验证密码等敏感字段 `#[serde(skip)]` 不写盘。
- TDLib JSON 只在 `src/store/` 转视图模型；状态层颜色用 `src/paint.rs` 的 `Rgb`，不要把 egui 类型塞进状态。

### 5.3 组件复用（按场景查表，别重画）

| 场景 | 唯一实现 |
|---|---|
| 通用控件：头像 / 开关 / 分段 / 单选行 / 玻璃卡 / 空态 / 加载 | `src/ui/components/widgets.rs` |
| 设置页控件：segment_bar / select_* / switch_* / button / pill_group / slider_* / card / option_card | `src/ui/components/settings_kit.rs` |
| 设置二级页壳：页头 68pt（滚动收缩 69→50）、正文 672pt 居中、毛玻璃遮罩 | `settings_kit::page_header` / `content_column` / `back_header` |
| 加载指示器（6 种 ldrs v1.1.9） | `src/ui/components/loaders.rs` |
| 分组栏 / 资料页分类栏 | `src/ui/components/folder_bar.rs`（`chat_bar`；`Width::FitCentered` / `Full`） |
| 信息型弹窗 | `settings_kit::modal_dialog`（见 V5） |
| 剧透遮罩（文本 / 媒体 / 富文本块 / 输入框 tint） | `src/ui/components/spoiler.rs`（`paint_media` / `paint_runs` / `paint` / `editor_tint` / `reveal*`；规格见 `docs/spec-spoiler-mask.md`） |
| 线性图标 | `src/ui/components/icons.rs`（见 §6.3） |

- 页面里不许再手画同类控件；缺组件先往 kit 补**通用**实现，不要各页复制。
- **剧透遮罩必须复用 `components::spoiler`**：媒体调 `paint_media`（只传 `AvatarPhoto` 低清缩略图，不许透原图），文本调 `paint_runs` + 把原文画成透明，编辑器只调 `editor_tint`；不许再自绘实心块 / 纯黑遮罩，也不许各页复制粒子逻辑。

### 5.4 依赖选型

- 能用稳定库就用库，但先确认必要：只选社区主流、维护活跃、版本稳定的；新增依赖在 `Cargo.toml` 注释里写选型理由与版本依据。
- 既定选型别乱换：SVG → `resvg`；图片解码 → `image`；二维码 → `qr-code-styling`；号码 → `phonenumber`；音频 → `rodio`；Lottie → `crates/lottie-player`。
- 媒体后端已定为 FFmpeg：用 `ffmpeg-sys-next` 9.1（Windows 是随 exe 分发的共享 DLL，Linux / macOS / Android 静态链接），开发包 / 静态库由 `packaging/` 的脚本自动下载并编译（见 `packaging/README.md`）；**不要**换回 `gstreamer-rs`，也**不要**引入 `ffmpeg-next`（它绑定的 `ffmpeg-sys-next` 版本与当前 9.1 不匹配）。视频壁纸兜底与视频贴纸同样在进程内解码，不要新增外部 `ffmpeg.exe` 依赖。

### 5.5 平台与 feature 隔离

- 开发必须同时考虑 Windows / Linux / macOS：窗口行为、路径、输入法、字体、系统 API、原生依赖、打包。
- 平台专属效果只在该平台实现，且必须 `#[cfg]` 隔离 + 合理降级（例：`src/ui/layout/video_wallpaper_stub.rs`）。
- `demo` / `inspection` / `dual-process` 三个 feature 对默认构建零影响；新增平台代码同理。

### 5.6 构建产物

- `ops_edit_file` **保留 mtime**，cargo 会跳过重编译：改完 Rust 必须 `find src -name "*.rs" -exec touch {} +` 再 `cargo build`；可用 `strings <exe> | grep <新字符串>` 确认新代码进了二进制。
- `[profile.dev] debug = "line-tables-only"`、依赖 `debug = false` 是为了控住 100GB+ 的 target 缓存；需要源码级断点时临时改回 `debug = true`，别提交。

## 6. 视觉与资源

### 6.1 颜色与主题

- 颜色只走 `theme::*` 函数（`text_primary()` / `window_bg()` / `glass_surface()` …），不写死常量。
- 切主题只调 `App::apply_settings`（内部 `theme::set_dark` + `window::set_dark_material` + `theme::apply`）。
- 无头像渐变只走 `theme::AVATAR_GRADIENTS` + `widgets::avatar`，不另建色表。
- 硬编码灰色 / 整屏纯灰 = bug（V5）。
- 尺寸 / 圆角 / 颜色照 Tailwind class 换算（px 当 pt）；设置页规格见 `docs/spec-settings-appearance.md`。

### 6.2 字体与 emoji

- 系统字体：`fontdb` 枚举 + `ttf-parser` 校验中文字形；缺字由 `egui_system_font_provider` 逐字兜底（`src/app/egui_ui.rs`）。
- emoji 走 `assets/fonts/apple.ttf`（`components/emoji.rs`，CBDT 位图 + png 解码）；国旗是 regional indicator 的 GSUB 连字，需 rustybuzz shaping（`emoji::paint_flag`）。
- 正文 / 标题字体链在 `theme.rs` 与 `app/egui_ui.rs`，改链前先读那里注释（中文字体排在链首）。

### 6.3 图标与官方资源

| 用途 | 实现 | 资源来源 |
|---|---|---|
| 线性 UI 图标 | `components/icons.rs`（resvg 渲染、主题色 tint、4px 桶缓存） | `scripts/gen-lucide.mjs` 生成 |
| Telegram 彩色 / 单色图标 | `components/tg_icons.rs` | `assets/tg/*.svg` |
| tgico 图标字体 | `components/tgico.rs` | `assets/fonts/tgico.ttf`（`scripts/gen-tgico.mjs`） |
| 符号图标字体 | `src/data/mod.rs`（`font_telegram()`） | `assets/fonts/telegram.ttf` |
| AI 供应商品牌 | `components/ai_icons.rs` | `assets/ai/*.svg`（换图标 = 换文件） |
| Stars 平台磁贴 | `components/platform_icons.rs` | `assets/tg/platform/*.png` |

- 原则：**有官方资源就直接使用**，不要手画，也不要用 Lucide 近似顶替。
- 加图标先在生成器表里追加再重新生成，不手改产物（`lucide_data.rs` / `tgico_data.rs` 等）。
- 应用图标：`assets/app/` 下是 `icon-512.png`（运行时窗口图标）、`icon.ico`（build.rs + winresource 编进 exe 资源段）、`icon.icns`（macOS 打包）；换图标三件一起换，不要另画。

### 6.4 加载指示器

- 只用 `src/ui/components/loaders.rs`（6 种 ldrs v1.1.9 加载器：几何取原始 SVG path，虚线 / 速度 / track 透明度一致）。
- 设置页 `LoadingStyle` → `loaders::Style`（`from_loading_style`）；全局不定态 `widgets::spinner_at` 固定 ring2。
- 不要手绘圆弧或另建 loader。

### 6.5 二维码与 TGS

- 二维码：`components/qr.rs` 用 `qr-code-styling 0.2.4`（Rounded 连接式圆角、ExtraRounded 定位角、Dot，L 级纠错，中心嵌 `assets/app/icon-512.png`），`render_svg()` → resvg 2× 光栅化。解码验收用 rxing / ZXing（rqrr 对 ExtraRounded 过严）。
- TGS：统一 `crates/lottie-player`（`AnimCache` + `Player` / `FrameRenderer`），纹理上传在 `components/sticker.rs`；页面不要直接调 tlottie。
- 授权页插图 `sticker::asset_once`（LoopCount = 1，停最后一帧）；贴纸消息 / 设置插画用循环 `asset`；两步验证密码猴是输入联动特例。
- 演示素材用 `TD_STICKER_DIR`（不入库）。

### 6.6 毛玻璃、壁纸与视频

- 真实背景模糊只走 `src/ui/layout/frost.rs`（grab-pass：抓帧 → 横向高斯 + 2× 降采样 → 纵向高斯 → 带纵向 coverage 合成）；页头 / 资料页顶栏收边用 `frost_faded`，不要叠同色遮罩。半径按物理像素连续解析（不做 2^N 量化）。不支持 GL3.3 时自动禁用并退回 `backdrop::paint_cover`。
- 例外：**对话列表页头**仍用 `backdrop::paint_cover`（遮罩色 = 背景色，内容淡出）；别把 frost 加回去。
- 渲染器在 `App::ui` 根部经 `frost::handle_id()` 放进 egui ctx；GL 资源只在 paint callback 创建、`App::on_exit` 销毁。
- 视频壁纸：`layout/video_wallpaper.rs` 用 Media Foundation 解 RGB32（后台线程、按 pts 控速、丢旧帧）；打不开自动换 `layout/ffmpeg_video.rs`（复用 `FFmpegPlayer` 进程内解码：循环、输出长边 ≤ 1600、D3D11VA 优先并自动降级软解、静音、HDR 回退 SDR 色调映射）。**不要**给 MF 帧做上下翻转。
- 视频、壁纸兜底与视频贴纸共用链接进来的 FFmpeg 运行时，不再有外部 `ffmpeg.exe` 路径与 `TD_FFMPEG_HWACCEL`；强制软解仍看 `TD_FORCE_SW_DECODE`。

### 6.7 Toast

- 唯一宿主 `components/toast.rs`：业务只调 `toast::success/error/warning/info`（356 宽 / 圆角 12 / p-4 / 语义色燃烧线 / 400ms 滑入 / 悬停暂停 / 下滑关闭 / 最多 4 条）。
- 位置与自动关闭时长是全局调试项（`set_placement` / `set_duration_ms`），入口在设置 → 开发者选项。
- 卡片文字排版用 `Color32::PLACEHOLDER`，绘制时按 alpha 上色；阴影同样乘 alpha。页面里不要自建假 toast / 状态条。

### 6.8 窗口材质与命中测试

- 材质按页面切：登录流程（开屏 / 手机号 / 验证码 / 两步验证）用**云母**，主界面用**亚克力**；由 `App::sync_backdrop` → `window::set_backdrop` 切 `DWMWA_SYSTEMBACKDROP_TYPE`，Win10 自动退化为亚克力。
- 云母模式不要再铺整窗 `chrome_glass` 半透明层；`clear_color` 始终全透明。
- 无边框四边缩放走 WM_NCHITTEST：先按 `SM_CXSIZEFRAME + SM_CXPADDEDBORDER` 判热区（最大化跳过），**再**处理标题栏按钮与 `HTCAPTION`；缩放判断必须在 `HTCAPTION` 之前。

### 6.9 资源加载（`assets/`）

- **资源不进二进制**：图标 / 字体 / TGS / shader / 模型 / 语言包一律走 `crate::assets::bytes` / `assets::text` 按需读盘并缓存；**不要**再写 `include_bytes!` / `include_str!` 读 `assets/`（没有例外）。
- 位置：桌面 `<exe>/assets/`（macOS 是 `Contents/Resources/assets/`，debug 构建再兜底仓库根目录）；Android 是 APK 的 `assets/`，由 `android_main` 注入的 `AAssetManager` 读——key 与桌面一致，都以 `assets/` 开头、统一用 `/` 分隔。
- 新增资源只做两件事：文件放进 `assets/`，调用点用 `assets::bytes/text` 取。`build.rs`（`stage_assets`）与三平台打包脚本整目录拷贝，不用登记。
- 缺失一律降级、不 panic（H12）：`bytes()` 返回空切片并打一次日志；启动时 `assets::startup_check()` 集中报出缺哪些关键资源。

## 7. 文案与本地化

### 7.1 文案入口

- 先减后接：文案按 V10 减到不能再减，剩下的才轮到下面的语言包键 / 自有键（见 H14）。
- 所有 UI 文案经 `widgets::text` / 设置页 `paragraph` / `section_header` / `empty_state` / `placeholder` 渲染，自动 `i18n::tr_own`。
- 不要在 `ui.painter().layout_no_wrap` 里裸写；`tr_own` 没命中的长文案保留中文，并在 `src/i18n.rs` 显式映射里补 key。
- **设计新页面先用语言包键把界面画完**：动笔前先确认 TDLib 语言包里有没有表达同一个概念的键，有就直接用语言包键、按语言包措辞落中文原文（见 §7.2），不要为了读起来顺口另造一套中文。布局需要的标题、按钮、字段、状态文案，能由语言包键覆盖的一律不许自起中文。
- **只有语言包确实没有时才写自有键**：判断标准是本项目的**自有功能**（AI、Mini App、翻译门控、双进程、开发者工具等）在语言包里找不到语义相同的字符串。同一概念只登记一次，已有语言包键的概念禁止再登记自有键（分片会覆盖 `zh-to-key.json` 的反查结果，排查成本极高）。
- **自有键怎么落地**：在 `assets/lang/keys/<area>.json` 里加一条 `"<页面里写的中文原文>": "own:<English>"`（area 取 message / settings-account / settings-misc / profile / overlays / shell / appdata），页面照常写中文原文、由 `tr_own` 反查，**不需要改代码**；提交前跑 `python scripts/check-i18n-keys.py --area <area>`。英文值必须是能独立成立的界面文案（`No options`，不是 `no option here`）。页面里不要直接写 `tr_owned("SomeKey")` 拼英文。

### 7.2 key 必须回语言包查（不能按中文猜）

- 改文案前先在语言包里找同一界面：优先界面资源键（`{CustomResource X}` 形式），其次 ViewModel 与设置页代码里的 `Strings.X`；**用完全相同的 key**。
- 例：设置主页 `SettingsPage.xaml` → `Settings` / `MyProfile` / `Appearance` / `PrivacySettings` / `NotificationsAndSounds` / `DataSettings` / `Filters` / `Devices` / `Language` / `PrivacyAdvanced` / `MenuTelegramStars` / `GramEarnings` / `WalletAttachMoney`；语言页 `SettingsLanguagePage.xaml` → `Language` / `Search`。
- `assets/lang/zh-to-key.json` 只是已有文案的兜底反查表，**不能用来发明新 key**；语言包没有对应文案时按 §7.1 登记自有键

### 7.3 语言包与区号

- 手机区号用 TDLib `getCountries`（`WaitPhoneNumber` 与扫码的 `WaitOtherDeviceConfirmation` 都要请求）。
- 语言包：本地缓存优先 + 在线补齐。`scripts/fetch-langpack.py` 可离线预取（en 兜底到 `assets/lang/unigram-en.json`）；启动只读本地，TDLib 连上后 `getLocalizationTargetInfo` 更新列表，切语言时 `synchronizeLanguagePack` + `getLanguagePackStrings` 缓存到 `<数据目录>/langpack/<id>.json`。
- 优先级固定：当前语言包 → `assets/locales/*.json`（按 zh-CN 原文反查 key）→ `assets/lang/unigram-en.json` → 自有文案。
- **不要复用 `lng_*` 形式的旧键。**

### 7.4 语言识别（翻译门控）

- 走 `src/translate/lang_detect.rs` + `crates/langdetect`（模型 `assets/langdetect/language_detector.tflite`），提供 `detect_language` / `detect_languages` / `decide_should_translate`；不要用字符启发式 mock，也不要发网络请求。Windows 依赖 `crates/langdetect/vendor/tensorflowlite_c.dll`（build.rs 拷到 exe 旁）。

## 8. 交互红线（逐条对应已修 bug）

- **V1 入口可见性 = 权限判定**：编辑 / 管理 / 删除 / 邀请 / 置顶 / 撤销类入口，必须由数据层的**单一判定函数**（如 `profile::can_edit_info(&data)`）给出布尔值，UI 只在为真时渲染；不许用 `chat.kind == Group` / 字段非 None 之类的近似条件，也不许只置灰。判定依据 TDLib 真实权限（`chat_permissions.can_change_info`、管理员位、`is_creator`、`restriction_reason`、会话类型 / 机器人）。**第二层防御**：直达路由 / 命令处理端再判一次，不合法就 toast 拒绝。判定函数要有单测（群主 / 管理员 / 普通成员 / 频道 / 私聊 / 机器人）。
- **V2 工具条按钮必须是自身功能**：顶栏 / 标题栏 / 工具栏的按钮做它名字说的事（「更多」= 菜单，「搜索」= 搜索），不许拿「跳到别的页面」占位、不许空实现；菜单条目按会话类型 / 权限 / 状态动态决定，接不上 TDLib 的不显示，不画点了没反应的假按钮。
- **V3 每个动作必须有可见结果**：点击后至少「进行中指示 / 结果 / toast 错误 + 日志」三者之一，**禁止静默 return**（例如「没配 AI Key 就什么都不做」）。外部依赖失败（网络、TDLib 拒绝、需要 Premium）一律 `toast::error` + 日志。
- **V4 翻译走官方接口**：右键翻译默认 TDLib `translateText`；AI 供应商只能是用户在「设置 → 翻译」里显式选择的备用提供方。三种展示模式（0 弹窗 / 1 气泡内附加 / 2 原位替换）都要实现，默认 0，弹窗按 V5 的信息型弹窗规格实现。新增 TDLib 请求必须同时接响应（`src/tdlib/queue.rs` 的 key + `on_p0_response`）。
- **V5 遮罩 / 弹窗只有一种画法**：信息型弹窗（含资料页钱包卡的收款 / 二维码）一律 `settings_kit::modal_dialog`（遮罩 black/40、圆角 16、56pt 标题栏 + 32pt 关闭钮、p-5 可滚动内容、60pt 按钮条）；**禁止页面自绘 `egui::Modal` 遮罩卡片**。整屏压暗 / 模糊的浮层（资料页大卡、图片查看器）只允许 `frost::Frost` 或 `backdrop::paint_cover`，颜色 / alpha 必须来自 `theme::*`。短内容弹窗 `auto_shrink`；插图用 `sticker::asset(ui, "assets/animations/*.tgs", px)`（缺失自动图标兜底）。
- **V6 圆角容器里的 hover / 选中底色**：必须同圆角 `rect_filled(rect, 同行圆角, 色)` 且 `with_clip_rect(行矩形)`；不许直角矩形铺在有圆角容器里，也不许填充层排在容器不透明底之下。资料页 tab 行统一走 `profile_content::common` 的共用 hover。
- **V7 先找到对应实现再动手**：改界面 / 文案前，先找到同一界面的既有规格与语言包 key，按规格落地。查不到对应 key 时**禁止编造 key**。窗口结构差异（尺寸、标题栏、字段顺序、按钮条、文案）本身就是 bug，不允许「看起来差不多」收工。
- **V8 视觉类改动必须截图对比 web**：交付前用 `scripts/shot.ps1 -TopMost` 或 egui-mcp 截「改前 / 改后」并与 web 同页对照；只编译通过不算完成。
- **V9 设置页不留常驻说明条**：页面内容与 web 一致；未接入的能力用状态栏临时提示 标注「未验证」，不要把「mock / 未验证」说明条塞进正文。
- **V10 界面自己解释，文案最小化（高频生效）**：任何新增或改版页面，**默认不写文案**，先让布局、视觉层级、间距和清晰的可用性把话说清楚；文案只在「不写会做错」时补，而且补最短的一句。
  - **默认删除**：次要标签、说明文字、辅助文案、描述性副标题、冗余微文案——包括控件下方再解释一遍控件名、标题后又加一句分组说明、状态已由开关 / 选中态 / 图标表达却再补一行字、「点击这里…」式操作提示、以及对显而易见的后果的铺陈。
  - **默认由界面自己解释**：视觉层级（字号 / 字重 / 颜色 / 图标）、间距与分组（留白、分隔线、卡片边界）、控件状态（开关、选中、禁用、进度）、位置与对齐、空态占位与骨架。能用它们区分的关系不许改写成文字。
  - **唯一保留条件**（三者之一）：不写会用错；不写会误以为已经生效；不写无法从视觉得到（不可逆 / 费用 / 权限后果、危险确认、视觉表达不出的硬性约束）。保留时用最短说法，不写解释性从句，不重复控件名。
  - **施工顺序**：先做布局与层级 → 再逐条删文案 → 删不掉且有保留条件的才补文案。想补文案前先问一遍「能不能用层级 / 间距 / 状态解决」，能就不许写。
  - **判定**：删掉这行字用户仍然能把事做完 = 这行字不该有；删掉后用户会做错或误判 = 才会保留。新页面 / 改版页面交付时，把保留的每一条文案列出来，逐条说明保留理由。
  - 保留下来的文案一律走语言包键或自有键（§7.1），不许硬编码；反过来也不许「为了让文案能接翻译键」保留本来该删的说明文字（见 H14）。

## 9. 调试与验收

### 9.1 egui-mcp 静默调试（首选）

- 构建：视觉改动用 `--features demo,inspection`；**无 UI 改动的 bug / 交互 / 真实数据验证**用 `--features inspection`（TDLib 环境）。
- 启动：`scripts/egui-mcp-app.ps1`（Windows，SW_SHOWNOACTIVATE 不抢焦点）/ `scripts/egui-mcp-app.sh`（Linux/macOS，未真机验证）。
- 流程：`attach` → `screenshot` / `widget_tree` → `click` / `type_text` / `press_key` / `scroll` / `drag` → `screenshot`；`wait_for` 等动画或异步 UI。
- 实现是 eframe 官方 `egui_inspection` + crates.io `egui_mcp 0.4.0`（必须与 egui 同代；0.3.0 连 0.38 会 `os error 10054`）：**不要自研 bridge / MCP server**。默认构建零影响，运行时由 `EGUI_INSPECTION` 打开。
- 限制：组件树来自 AccessKit，只收录调用过 `Response::widget_info` 的控件（本项目目前 0 处），实际用「截图 + `click {pos}`」；窗口必须能出帧（最小化 / 完全遮挡会超时）；协议无鉴权，只能绑 loopback。

### 9.2 截图脚本（Windows 交互桌面）

- `scripts/shot.ps1`（DPI 感知；`-TopMost` 临时置顶、`-ProcId` 锁实例）、`scripts/click.ps1`（逻辑坐标点击）、`scripts/wheel.ps1`（滚轮）。
- 截图放 `shots/`（不入库）；多开时一律带 `-ProcId`。

### 9.3 调试钩子（TD_*）

| 钩子 | 作用 |
|---|---|
| `TD_SETTINGS_PAGE=<key>` | 直达设置二级页；key 见 `src/data/settings_page.rs::from_key`（home / appearance / theme / wallpaper / edit-profile / folders / notifications / privacy / storage / storage-detail / devices / proxy / language / translate / ai-* / advanced / developer / wallet / stars / gram-revenue） |
| `TD_VIEW=splash\|login\|code\|password\|recovery\|register\|email\|email-code` | 直达登录流程页面（配示例授权态） |
| `TD_SPLASH_AT` / `TD_SPLASH_FADE_AT` / `TD_REVEAL_MS` | 冻结开屏 / 退场遮罩 / 覆盖切页淡入时长 |
| `TD_THEME=light\|dark`、`TD_ACCENT=#rrggbb`、`TD_WALLPAPER=<id>` | 主题 / 强调色 / 壁纸 |
| `TD_OPEN_CHAT=<chat id>` | 启动即打开会话 |
| `TD_PROFILE=self\|<id>`、`TD_PROFILE_TAB=<tab>`、`TD_PROFILE_SCROLL=<pt>` | 资料页及其标签 / 滚动位置 |
| `TD_EDIT_DIALOG=avatar\|phone\|username\|…` | 配合 edit-profile 打开对应弹窗 |
| `TD_TOAST_DEMO` / `TD_TOAST_POS` / `TD_TOAST_MS` / `TD_TOAST_COUNT` | 真 Toast 演示与堆叠回归 |
| `TD_LOGIN_PHONE` / `TD_LOGIN_SETTINGS` | 登录页号码与设置弹窗 |
| `TD_DOWNLOADS=1`（+ `TD_DOWNLOADS_DEMO=1`，仅 debug） | 下载管理器 |
| `TD_STICKER_DIR=<dir>` | 演示贴纸素材（不入库） |
| `TD_DEV_LANG=<text>` | 开发者「翻译门控测试」跑一次真实语言识别 |

- 这些只是**调试入口**，不是正式设置。完整清单以代码为准：`grep -rhoE 'TD_[A-Z0-9]+' src | sort -u`（目前 100+ 个）——**不要把完整清单抄回本文**。

### 9.4 验收证据

见 H4 与 V8：逻辑改动留单测（允许 / 拒绝两侧），视觉改动留改前改后截图 + `docs/changes/` 的「改前现象 → 改后现象」。没有证据不算修好。

## 10. 发布与打包

- 布局固定为 **exe + `assets/` + `bin/`**：资源（图标 / 字体 / TGS / shader / 模型 / 语言包）由打包脚本整份拷成 `<exe>/assets/`（macOS 是 `Contents/Resources/assets/`，Android 打进 APK 的 `assets/`），运行时由 `src/assets.rs` 读取（规则见 §6.9）；Windows 的 FFmpeg 运行时是主程序旁的 `avcodec-*` / `avformat-*` / `avfilter-*` / `avutil-*` / `swresample-*` / `swscale-*` DLL（exe 的导入表依赖，必须在 exe 同级）；其它原生依赖（tdjson / TFLite）放 `<exe>/bin/`，查找走 `src/paths.rs::native_file`；Windows 启动时 `SetDllDirectoryW(<exe>/bin)`。
- **不再分发 / 调用 `ffmpeg.exe`**：主播放、视频壁纸软解兜底与 WebM 视频贴纸 alpha 全部进程内解码。Windows 的共享 DLL 构建与 Android 的静态库都带 `libvpx-vp9`；Linux / macOS 的 `build-host.sh` 尚未启用 `--enable-libvpx`，贴纸会退回缩略图（未在目标平台验证）。
- 新增原生依赖：三个打包脚本（`package.ps1` / `package-linux.sh` / `package-macos.sh`）各加一条收集规则，并更新 `packaging/README.md` 的布局表；`assets/` 由脚本整份拷贝（Android 走 aapt2 `-A <stage>/assets`），新增资源不用改脚本，但**改布局**要五处一起改：三个桌面脚本 + `package-android.sh` + `packaging/windows/tdeeeg.nsi`。
- CI（`.github/workflows/ci.yml`）只做三平台 check / build / test + lint 扫描 + IPC 单测；不打包、不跑 fmt / clippy（存量未清，见 H2；本地交付口径见 H13）。

## 11. 硬性规则

- **H1 规则文件修改需授权**：未经用户明确许可，不得修改 `AGENTS.md`（新增 / 删除 / 改写都算）；只能在授权范围内改。
- **H2 禁止用抑制属性压检查**：不得用 `#[allow(...)]` / `#![allow(...)]` / `#[ignore]` / `--no-verify` / `--cap-lints allow` 消警告或绕过检查；问题必须解决（没人用的代码就删，没接完的接线删掉，平台 / feature 差异用 `#[cfg]`，生成代码改生成器）。确实无法消除时（FFI、生成数据表、平台占位）只允许**最小作用域** `#[expect(lint, reason = "…")]`（lint 不再触发会报错，避免过期抑制）；`#[allow]` 仅在 `#[expect]` 不可用时且同行写清原因；**禁止 crate / 模块级 `#![allow]`**。构建 / clippy / test 的新警告必须清零再交付；存量按 `bash scripts/check-lint-suppressions.sh` 逐项清，改动过的文件不得新增，提交前跑 `--changed`。
- **H3 无 UI 改动禁用 demo**：没有 UI 改动时，bug 复现 / 修复验证、回归、实际数据与交互测试全部用 TDLib 构建（`cargo build` / `cargo run` / `--features inspection`）。demo 只用于界面样式截图，且不得据此宣称 bug 已修复（详见 §4）。
- **H4 修复必须留证据**：权限 / 可见性 / 菜单条目类逻辑改动手写单测（允许与拒绝两侧）；视觉 / 弹窗 / 遮罩类改动留截图，并在 `docs/changes/` 写「改前现象 → 改后现象」。
- **H5 改动历史**：写在 `docs/changes/`（规则见 `docs/README.md`）。
- **H6 架构同步**：改架构时同步本文 §2 的仓库结构表（旧 `MIGRATION.md` 已于 2026-12 移除，结构以本节为准）。
- **H7 未验证要标注**：没在真机验证的能力必须标「未验证」，不要写成已支持。
- **H8 开发者选项只在 debug 构建存在**：设置 → 开发者选项的**入口、页面与效果代码**一律 `#[cfg(debug_assertions)]`
  （菜单项、`SettingsPage::Developer` 路由与页面分支、`developer.rs` / `dev_kit.rs`、`dev_*` 设置字段及其消费点）。
  release 构建里这些代码**不编译**，不是运行时隐藏；新增开发者功能时同样要在 `cargo check --release` 下确认不存在。
- **H9 开发者选项的文案不接翻译键**：该页是开发调试工具，文案直接写中文硬编码，**不走** `tr_own` / `tr_text` /
  `own-en.json`，也不要为它补 key；i18n 调试标记对开发者页的文案不做要求。
- **H10 调试开关进设置，不新增环境变量**：能用设置项表达的调试开关（例如未接翻译键标记）必须放进开发者选项并随
  `Settings` 持久化；**不要**再为它加新的 `TD_*` 环境变量。（`TD_*` 只保留给「启动前就要生效、没有设置界面入口」的场景，
  如 `TD_SETTINGS_PAGE` 直达、截图钩子。）
- **H11 借用检查不是 clone 的理由**：borrow checker 报错先改结构，不许「无脑 clone」压过去。按顺序试：缩小借用作用域、
  拆分字段借用（`let (a, b) = (&mut self.a, &self.b)`）、改用索引或 `std::mem::take` / `Option::take`、把「先读快照再写」
  拆成两步、确需共享所有权时才用 `Rc` / `Arc`。
  允许 clone 且必须在调用点写一行注释说明理由的情况只有三种：类型是 `Copy`；跨线程 / 跨帧确实需要拥有数据；
  公开 API 本来就要把所有权交给调用方。**禁止**：循环里 clone 大集合、clone 完立刻 `mut` 再写回、为绕开借用错误
  整份复制 `ChatStore` / 消息列表 / `Settings` / 大 `Vec`。
- **H12 生产代码禁 `unwrap()` / `expect()` 兜外部数据**：`src/**` 的 `#[cfg(test)]` 之外，处理 TDLib JSON 与 update、
  文件 / 网络 / FFI、`HashMap` / `Vec` 取值、可空字段时不得 `unwrap()` / `expect()`；改用 `?`（函数返回 `Result`）、
  `ok_or_else` + `toast::error` + 日志（见 V3）、`unwrap_or` / `unwrap_or_default`、`if let` / `let else`。
  只允许三种例外，`expect` 必须写清失败含义：编译期可证明恒成立的常量解析、锁 poisoning（注释说明为何宁可崩）、
  测试代码。存量不要求一次清完，但**改动路径不得新增**，触碰到的函数顺手收敛（口径同 H2 的 `--changed`）。
- **H13 没跑就不许说「通过」**：宣称「测试通过 / 编译通过 / 已修复 / 无警告」前必须真的执行过对应命令并看过输出，
  结论里写清跑了什么、结果如何。禁止用 `cargo build` 代替测试、用 demo 构建代替真实链路（见 H3）、用「看着没问题」
  代替运行。改完 Rust 的最低验证集：`cargo check --all-targets`、`cargo test`（或说明为何不相关）、`rustfmt` 只作用于
  改动文件（整文件会带入大量无关重排时，只格式化本次改动的块并说明）、`bash scripts/check-lint-suppressions.sh --changed`；
  跑了 clippy 就写结果。跳过任一项必须在结论里逐条写「未运行：<命令>（原因）」并按 H7 标「未验证」；
  fmt / clippy 的存量问题不算本次失败（见 §10 / H2），新增警告必须为零。
- **H14 文案最小化优先于补翻译键**：没必要的标签 / 说明 / 辅助 / 描述性文字和微文案一律删除，**不得**以「这句话能接上语言包键或自有键」为理由保留（见 V10）；新增页面的默认状态是「零说明文案」，每一句保留下来都要能在交付说明里给出 V10 的保留条件。先把文案减到不能再减，再按 §7.1 给剩下的接键。
