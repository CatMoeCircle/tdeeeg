<h1 align="center">tdeeeg</h1>

<p align="center">
  <a href="https://github.com/deepseek-ai/deepseek-harness"><img src="https://img.shields.io/badge/powered_by-dsh-4D6BFE?style=flat-square&logo=deepseek&logoColor=white" alt="powered by dsh"></a>
</p>

<p align="center">
  <a href="README.en.md">English</a> | 简体中文 | <a href="README.ru.md">Русский</a>
</p>

> ⚠️ **本项目处于活跃开发阶段。** 多数核心功能已经落地，但项目仍在持续打磨，可能出现不稳定或显示不符合预期的部分。欢迎试用并提交 Issue。

tdeeeg 是一款用 **Rust** 与 [egui](https://github.com/emilk/egui) 编写的第三方 Telegram 桌面客户端。界面由 eframe / egui 直接绘制，Telegram 协议由 [TDLib](https://core.telegram.org/tdlib) 提供；在官方客户端之外，它尝试带来一种不同的界面与交互体验。项目由 AI Agent 工具完成全部开发工作。

![主界面](screenshot/screenshot1CN.jpg)
![聊天与媒体](screenshot/screenshot2CN.jpg)

## 平台说明

### Windows

主要开发与验证平台。原生无边框窗口、Win11 标题栏按钮与四边缩放（接管 `WM_NCHITTEST`），Win10/11 云母 / 亚克力材质；原生依赖通过动态加载接入，安装版布局固定为 `exe + bin/`。

### macOS

当前维护者暂无 macOS 设备，macOS 版本尚未真机验证或打包。代码已按平台隔离（`#[cfg]` + 合理降级），欢迎有 macOS 环境的开发者尝试构建并协助完善。

### Linux

Linux 版本已纳入编译目标与打包脚本，但未做充分的可用性验证，主要受限于维护精力。欢迎有兴趣的开发者协助适配并提交 PR。

> 未经真机验证的能力以「未验证」标注，不视为已支持。

## 关于贡献

本项目本身即为纯 AI 开发项目，因此同样欢迎借助 AI 工具完成的提交。欢迎通过 PR 一起完善应用。提交时建议附上测试环境、构建步骤与验证结果，以便后续维护与合并。

## 开发环境准备

### 1. TDLib

将编译好的 TDLib 动态库放入 `packaging/bin/<platform>/`：

| 平台 | 文件 |
|------|------|
| Windows | `tdjson.dll` |
| macOS | `libtdjson.dylib` |
| Linux | `libtdjson.so` |

`build.rs` 会把上述库铺到 `target/<profile>/bin/`。

### 2. 环境变量

在项目根目录创建 `.env` 文件，填入你的 Telegram API 凭据：

```env
TG_API_ID=123456
TG_API_HASH=xxxxxxxxxxxxxxxxxxxxxxxxxxxxxx
```

可在 [my.telegram.org](https://my.telegram.org/) 申请获取。凭据缺失时 `build.rs` 只告警，也可在登录设置里补填（自定义 `api_id` / `api_hash` 必须成对填写）。

### 3. Rust 工具链

安装 [Rust](https://www.rust-lang.org/)（stable，edition 2021）与 [VS Code](https://code.visualstudio.com/) + [rust-analyzer](https://marketplace.visualstudio.com/items?itemName=rust-lang.rust-analyzer)。Windows 上还需 MSVC 工具链与 WebView2 Runtime（Mini App 宿主用）。

## 构建与调试

```bash
# 正式客户端：TDLib 真实数据（默认）
cargo run

# 性能 / 发布验收：正式构建 + 真实 TDLib 数据
cargo run --release

# 示例数据版本：仅限新增 UI 界面的样式截图；不用于日常、实际数据、交互、性能或发布验收
cargo demo            # 等价于 cargo run --features demo

# 调试与验收
cargo build --features demo,inspection   # 样式截图 + egui-mcp 调试桥
cargo build --features inspection        # 真实数据 + 调试桥
cargo check --all-targets
```

- 数据目录默认**便携式**：开发构建放仓库 `run-data/`，发布构建放 exe 同级 `data/`；`cargo demo` 用独立目录 `run-data-demo/`。exe 目录不可写时降级到 `%APPDATA%/tdeeeg`。可在登录设置 / 数据与存储页写入 exe 同级 `tdeeeg-data-location.txt` 自定义位置，重启生效。
- 视觉改动交付前需截图与 web 同页对照（见 `AGENTS.md` V8）；`scripts/shot.ps1` 与 egui-mcp 是主要手段。

## 当前完成的功能进度

### 核心聊天
- [x] 登录流程（手机号 + 验证码 + 两步验证密码 + 扫码登录其他设备）
- [x] 聊天列表（分组、排序、搜索、归档、置顶、未读态）
- [x] 消息发送与接收（文本、图片、视频、文件、音频、贴纸）
- [x] 消息右键菜单（回复、转发、复制、删除、置顶）
- [x] 消息实体渲染（加粗、斜体、链接、代码块、引用、自定义 Emoji）
- [x] 表情管理器（贴纸、emoji、GIF，含标签 / 搜索 / 收藏）
- [x] 相册消息
- [x] 富文本消息（`messageRichMessage`）
- [x] 转发选择器
- [x] 消息多选操作
- [x] 消息翻译（TDLib 官方 + 可选 AI 备用）
- [x] 身份选择器
- [x] 消息回应显示（回应发送尚未接线）
- [x] 消息搜索
- [x] 消息编辑
- [x] 草稿消息同步（`setChatDraftMessage` / `updateChatDraftMessage`，按会话与话题保存并同步）
- [x] 全部翻译按钮
- [x] TON 转账 / 投票 / 日期 / 位置 / 清单等消息类型
- [x] 私密聊天（阅后即焚、加密状态条）
- [ ] 语音 / 视频通话（仅展示通话记录消息）

### 媒体与文件
- [x] 全局媒体查看器（图片 / 视频 / 相册浏览）
- [x] 视频边下边播（流式传输、倍速、沉浸控制条）
- [x] 自动下载设置（按对话类型、文件大小控制）
- [x] 下载管理器（持久化，实时进度）
- [x] GIF / 贴纸动画（TGS Lottie + WebP/WebM）
- [x] 故事查看（仅观看，无发布）
- [x] 音乐播放器（rodio、SMTC 系统媒体控制）

### 社交与互动
- [x] 个人资料页（含动态、群组 / 频道、礼物、钱包卡）
- [x] 联系人列表
- [x] 频道 / 群组 / 话题模式（List / Tabs）
- [x] 礼物展示
- [x] Premium 状态
- [x] 群组 / 频道管理操作（创建、编辑、成员管理）
- [x] 全局搜索框
- [x] Mini App（WebView2 宿主）
- [ ] 礼物购买与赠送
- [ ] Telegram Premium 功能展示

### 设置
- [x] 个人资料编辑
- [x] 隐私设置编辑
- [x] 自动下载设置
- [x] 存储位置修改
- [x] 代理设置（含系统代理）
- [x] 登录设备查看
- [x] 自定义 API ID / API HASH
- [x] 多账号支持
- [x] 通知设置
- [x] 分组文件夹管理
- [x] 主题自定义（含壁纸与模糊）
- [x] 国际化多语言支持
- [x] AI 供应商与翻译设置
- [x] 收藏贴纸与 GIF 推荐设置

## 关于 AI 辅助开发

本项目全程使用 [DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness) 辅助开发。

## 旧版客户端

更早的 Tauri + Vue 版本保留在同仓库的 [`tauri2` 分支](https://github.com/CatMoeCircle/tdeeeg/tree/tauri2)。`main` 分支是上面介绍的 Rust + egui 客户端，两边代码互不引用。

## License / 许可证

### 技术栈

仅列出本项目使用的**外部库**与**算法库**及其许可证 / 协议；完整来源与许可声明见 [THIRD_PARTY.md](THIRD_PARTY.md)。

| 库 / 组件 | 用途 | 许可证 / 协议 |
|---|---|---|
| eframe / egui / egui_glow 0.37、glow 0.17 | 界面绘制与 GL 渲染 | MIT / Apache-2.0 |
| egui_system_font_provider 0.37 | 系统字体逐字兜底 | MIT / Apache-2.0 |
| fontdb、ttf-parser、rustybuzz | 系统字体枚举、字形校验、旗帜连字 shaping | MIT |
| image 0.25、png 0.17 | 壁纸 / 附件图片解码（PNG/JPEG/WebP/GIF/TIFF/ICO） | MIT / Apache-2.0 |
| resvg 0.45 | SVG 图标光栅化 | MPL-2.0 |
| tlottie（Lottie 格式） | TGS / Lottie 贴纸动画光栅化 | MIT |
| qr-code-styling 0.2.4 | 登录二维码（圆角、定位角、logo 嵌入） | MIT |
| rodio 0.23 | 音乐播放（MP3/FLAC/AAC/Ogg/WAV） | MIT / Apache-2.0 |
| ffmpeg-sys-next 9.1（FFmpeg 9.1，Windows 共享 DLL、其它平台静态链接） | 视频 / 语音 / 流媒体解码与硬解（H.264/H.265/VP8/VP9/AV1、AAC/MP3/FLAC/Opus/Vorbis；Windows D3D11VA、Android MediaCodec 直出）；壁纸兜底与 WebM 贴纸 | LGPL-2.1+（FFmpeg；绑定层 MIT） |
| ureq 2 | HTTPS 请求（iTunes 封面兜底） | MIT / Apache-2.0 |
| phonenumber 0.3 | 手机号格式化（libphonenumber 元数据） | Apache-2.0 |
| windows 0.61、webview2-com 0.38 | 原生窗口 / DWM / SMTC、Mini App WebView2 宿主 | MIT / Apache-2.0；MIT |
| libloading 0.9 | tdjson 动态加载 | ISC |
| serde / serde_json 1 | 设置状态与 JSON 持久化 | MIT / Apache-2.0 |
| langdetect（本地 crate，基于 MediaPipe LangID + TFLite） | 本地语言识别 | Apache-2.0 |
| Plan 9 runetype（随 langdetect 分发） | UTF 字符分类表 | 文件内 MIT 式 notice（非 LPL-1.02，随 Apache-2.0 双重声明） |
| Lucide 图标（生成物） | 线性 UI 图标 | ISC |
| ldrs 1.1.9 | 6 种加载指示器 | MIT |

本项目基于 [AGPL-3.0](https://www.gnu.org/licenses/agpl-3.0.html) 发布，完整条款见 [LICENSE](LICENSE)。第三方资源的来源与许可声明见 [THIRD_PARTY.md](THIRD_PARTY.md)。
