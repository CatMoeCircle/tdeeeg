# 打包与发布布局

三平台共用同一套运行时契约：

```
tdeeeg/
  tdeeeg(.exe)            主程序
  assets/                      运行时资源：图标 / 字体 / TGS / shader / 模型 / 语言包 /
                               语言识别模型（不编进二进制；查找规则见 src/assets.rs）
  avcodec-*.dll, avformat-*.dll, avfilter-*.dll, avutil-*.dll,
  swresample-*.dll, swscale-*.dll
                               FFmpeg 运行时（Windows 必需；主程序旁，导入表依赖）
  bin/tdjson.dll                TDLib 后端（必需；缺失时无法登录/同步真实数据）
  bin/tensorflowlite_c.dll      本地语言识别（可选；缺失时翻译门控降级）
  bin/tdeeeg-core(.exe)         双进程 core 进程（可选；`dual-process` 构建的 `[[bin]]`，存在才收集）
  bin/WebView2Loader.dll        Mini App 宿主 loader（仅 GNU 工具链构建需要；MSVC 静态链接，默认不出现）
```

- **Mini App**：Windows 默认用 WebView2（依赖系统已安装的 Microsoft Edge WebView2 Runtime，缺失时 Mini App 入口如实提示不可用；`webview2-com` 0.38 的 COM 绑定，MSVC 下 `webview2-com-sys` 静态链接 `WebView2LoaderStatic`，**发布包不需要 WebView2Loader.dll**；只有 GNU 工具链构建才由 `build.rs` 从 cargo registry 拷 `WebView2Loader.dll` 到 `target/<profile>/`，`packaging/package.ps1` 会把它收进 `bin/`）。Linux / macOS 可开 `wry-backend` 用 wry；Android 走原生 `MiniAppSheet` 抽屉（系统 WebView + JNI，见 `packaging/android/kotlin/com/catmoecircle/tdeeeg/MiniAppSheet.kt`）。

- **资源独立成 `assets/` 目录**：不用 `include_bytes!` / `include_str!` 编进二进制。
  发布包把仓库 `assets/` 整份拷成 `<exe>/assets/`（macOS 是 `Contents/Resources/assets/`，
  Android 是 APK 里的 `assets/`），运行时由 `src/assets.rs` 按需读取并缓存（进程内只读一次）。
  查找顺序：`<exe>/assets` → `<exe>/bin/assets` →（macOS）`<exe>/../Resources/assets` →
  （debug）仓库根目录。缺文件时各调用点降级为图标 / 占位图，并在 stderr 打印一次；启动自检
  `assets::startup_check()` 会集中报出缺失的关键资源。
  开发构建不需要手动拷：`build.rs` 会把 `assets/` 铺到 `target/<profile>/assets/`。
- **原生依赖进 `bin/`**：`src/paths.rs` 统一按 `<exe>/bin/<name>` 查；启动时
  `SetDllDirectoryW(<exe>/bin)` 让 tdjson 的传递依赖也在 `bin/` 解析，不写系统目录、不用配 PATH。
- **`bin/tdeeeg-core(.exe)` 也放 `bin/`**：双进程模式下 UI 拉起的后台 core 进程（`dual-process`
  feature 的独立 `[[bin]]`），和原生依赖同一落点——Windows / Linux 在 `<产物>/bin/`，macOS 在
  `Contents/MacOS/bin/`——所以 NSIS 安装段 `File /r bin`、卸载段 `RMDir /r bin` 已经覆盖，
  `packaging/windows/tdeeeg.nsi` 零改动。三个打包脚本只在 `target/release/tdeeeg-core(.exe)`
  存在时把它拷进 `bin/`；默认构建不开 `dual-process`，cargo 本就不产出它，所以缺失只打
  WARN、不阻断出包（与三个脚本及 [docs/multiprocess/06-rollout-plan.md](../docs/multiprocess/06-rollout-plan.md) P1-11 的口径一致；
  运行时缺 core 由 UI 自动回退同进程 + 一次性 toast）。Linux / macOS 显式 `chmod 0755`，deb 由 `cp -a "$APP/."` 自动带上；
  macOS 在整包 ad-hoc 签名前先单独签 `Contents/MacOS/bin/tdeeeg-core`（见下）。
- **媒体播放（FFmpeg）**：解码由 `ffmpeg-sys-next` 9.1 承担（Linux / macOS / Android 静态链接；
  Windows 是共享 DLL）：
  - 所有平台都按 `packaging/ffmpeg/minimal.sh` 的组件白名单**从 FFmpeg 9.1 源码精简构建**
    （`--disable-everything`，只保留播放所需的解封装 / 解码 / 解析器 / 协议，以及 ASS 字幕的
    avfilter + libass；不再用完整 FFmpeg / BtbN 共享包）。
  - Windows 由 `build-windows.sh` 在 MSYS2 MinGW64 里编 shared 构建：`avcodec` / `avformat` / `avfilter` /
    `avutil` / `swresample` / `swscale` DLL 由 `build.rs` 铺到构建目录，`package.ps1` 会把它们放到主程序旁；
    `avfilter` 内置 libass，负责 Windows 的 ASS/SSA 字幕渲染；Linux / macOS 与 Windows 使用
    同一套技术栈：静态 `libavfilter.a`（`build-host.sh` 的 `--enable-avfilter --enable-libass`）
    + 系统 libass 动态库（**理论接入，目标平台未实际验证**）；安卓使用独立的 `libass.so`
    （`packaging/android/fetch-libass.sh` 从 Maven Central 拉取固定版本的 libass-android
    预构建包并提取 `libass.so`，打包脚本自动收集，见下）
  - 视频解码 H.264 / H.265 / VP8 / VP9 / AV1；硬解优先（Windows D3D11VA / Android MediaCodec
    直出 Surface），失败自动回退软解
  - 音频解码 AAC / MP3 / FLAC / Opus / Vorbis
  - 容器 MP4 / MKV / WebM；MKV 内嵌字幕与多音轨切换
  - 传输：本地文件 + TDLib 未下载文件经 loopback HTTP Range + `downloadFile(offset,limit)` 边下边播
  - 输出：CPU RGBA 帧交给 egui 纹理；Android 全屏查看器走 MediaCodec → Surface 零拷贝直出
  - 源码：`src/media/ffmpeg_player.rs`（状态机）/ `ffmpeg_decoder.rs`（解码器选择）/ `android_surface.rs`
- **视频壁纸只有 Windows**：`src/ui/video_wallpaper.rs`（Media Foundation）与 `ffmpeg_video.rs`
  都是 `cfg(windows)`；Linux / macOS 用 `video_wallpaper_stub.rs` 占位，选中的视频壁纸
  自动退回图片/纯色（不需要额外的 FFmpeg 文件，媒体解码已静态链接进主程序）。

## Android（APK）

```bash
packaging/build-android.sh                  # 一键：下载并交叉编译 FFmpeg → cargo ndk → 出 APK
packaging/build-android.sh --skip-ffmpeg    # 复用 target/ffmpeg-android-<arch>-<ver>/
packaging/build-android.sh --force-ffmpeg   # 强制重新编译 FFmpeg
packaging/build-android.sh --abi x86_64     # 模拟器（没有现成 FFmpeg 库时只出无视频解码的包）
packaging/build-android.sh --install        # 出包后 adb install -r

packaging/package-android.sh                # 低层脚本：只打包（要求 .so 与 FFmpeg 已就绪）
packaging/package-android.sh --skip-build   # 复用 target/<triple>/release 的 .so 重新出包
```

`build-android.sh` 负责「从干净仓库到 APK」的全部前置步骤，**不需要手动下载任何东西**：

| 步骤 | 行为 |
|---|---|
| NDK / SDK / JDK / Kotlin | 按 `ANDROID_NDK_HOME` / `ANDROID_HOME` / `JAVA_HOME` / `KOTLIN_HOME` 或 `D:/AndroidToolchain/...` 探测，缺了就报错退出 |
| FFmpeg 源码 | 缺失时下载 `https://ffmpeg.org/releases/ffmpeg-<版本>.tar.xz`（`FFMPEG_VERSION`，默认 9.1）到 `target/.cache/ffmpeg`，**sha256 固定校验**，解压到 `target/ffsrc/ffmpeg-<版本>` |
| FFmpeg 编译 | `packaging/ffmpeg/build-android.sh`：先用 `build-libvpx-android.sh` 编 libvpx（VP9 透明贴纸必需），再 NDK 交叉编译 6 个 FFmpeg 静态库（含 `libavfilter.a`，供保调 `atempo` 使用）+ `libvpx.a` 到 `target/ffmpeg-android-arm64-<版本号>`；已经编过就跳过（`--force` 重编，旧产物缺 `libvpx.a` 或 `libavcodec.a` 里没有 `libvpx-vp9` 解码器会自动重编；`--skip-ffmpeg` 遇到这种旧产物会直接报错） |
| 依赖检查 | `packaging/bin/android-<abi>/` 里的 `libtdjson.so` / `libc++_shared.so` / `libcrypto.so` / `libssl.so`（TDLib，不随仓库分发），缺了在打包阶段报错 |
| 出包 | 调 `package-android.sh`：`cargo ndk` → `aapt2` → `d8`（Kotlin 胶水）→ `zipalign` → `apksigner` |

首次运行大约 5–15 分钟（基本都是 FFmpeg 编译），之后增量只要 1–3 分钟。

- **不是 Gradle 工程**：`aapt2 link` 出清单 + 资源，`jar` 塞 `lib/<abi>/`，`zipalign` 对齐，`apksigner` 签名。
  入口是 `libtdeeeg_lib.so` 导出的 `#[no_mangle] android_main`（见 `src/main.rs`）；唯一的
  `classes.dex` 来自 Mini App 面板的 Kotlin 胶水（`packaging/android/kotlin/`，`kotlinc` + `d8`，
  连 `kotlin-stdlib` 一起 dex 进去，所以清单是 `android:hasCode="true"`）。
- **清单**：`packaging/android/AndroidManifest.xml`。方向交给用户 / 设备（`screenOrientation="user"`）：
  手机默认竖屏走窄窗单栏（<640pt），横屏平板保持左右两栏；`configChanges` 把方向 / 键盘 /
  字号变化就地吃掉，避免 Activity 重建丢状态；
  `minSdkVersion=26`（rodio→cpal 的 Android 后端要 AAudio，API 26 才有）。
- **一个必要的链接期绕行**：glutin 在 Android 目标上仍会请求 `-lX11`（GLX 分支没被 cfg 掉），
  脚本会用 NDK clang 造空的 `libX11.so` 放到 NDK sysroot 让链接通过；`-Wl,--as-needed` 保证它
  不进产物的 DT_NEEDED（已用 `llvm-readelf -d` 复核）。NDK 升级后重跑脚本会重建。
- **工具链探测**：`ANDROID_NDK_HOME` / `ANDROID_HOME` / `JAVA_HOME` / `KOTLIN_HOME`，没有就按
  `D:/AndroidToolchain/{ndk/android-ndk-*,tgsstudio/sdk,tgsstudio/jdk,kotlin}`、`~/Android/Sdk`、
  `%LOCALAPPDATA%\Android\Sdk` 猜（Kotlin 编译器只服务于 Mini App 面板，缺了脚本直接报错退出）。
  交叉编译走 `cargo ndk`（NDK r28 起默认 16KB page 对齐）。
- **APK 里的原生库**（`lib/<abi>/`）：`libtdeeeg_lib.so`（本项目 cdylib，已 strip）+
  `libtdjson.so`、`libc++_shared.so`、`libcrypto.so`、`libssl.so`（TDLib 及其依赖，来自
  `packaging/bin/android-<abi>/`）+ `libass.so`（ASS/SSA 字幕，来自同一个
  `packaging/bin/android-<abi>/`，由 `packaging/android/fetch-libass.sh` 自动下载解压）
  + `libLiteRt.so`（语言识别，来自 `crates/langdetect/vendor/android-<abi>/`，
  缺失只降级）。`libz`/`liblog`/`libdl`/`libm` 走系统。
- **ASS 字幕（安卓 libass）**：与 Windows 同一套 libass 排版 / 样式 / 动画语义，但安卓是
  **直接调用独立 `libass.so` 的 C API**（不走 avfilter，也不需要重新编译 FFmpeg）：
  `io.github.peerless2012:ass:0.5.1`（libass-android 预构建；运行时 libass API 0x1704000，
  自包含 FreeType / FriBidi / HarfBuzz / Fontconfig / Expat / libunibreak；16KB 对齐，
  NEEDED 只有系统 `libz/libm/libdl/libc`）。AAR 29MB 固定版本与 sha256，只把 arm64-v8a 等
  目标 ABI 的 3MB `libass.so` 打进 APK；源码与许可声明见 `THIRD_PARTY.md` 和
  `packaging/android/assets/THIRD-PARTY-NOTICES.txt`。`build.rs` 链接 `libass.so` 与系统 `libz`，
  缺库时构建 / 启动直接失败（与 `libtdjson.so` 同口径，不静默降级）。系统字体走应用私有目录
  生成的可写 Fontconfig 配置；MKV 内嵌字体附件用 `ass_add_font` 注册。
- **音视频运行时（FFmpeg 静态链接）**：解码走 FFmpeg（`ffmpeg-sys-next` 9.1，静态链接进
  `libtdeeeg_lib.so`，APK 里不需要任何额外 `.so`）。`packaging/ffmpeg/build-android.sh` 用 NDK
  交叉编译 `--enable-mediacodec --enable-jni` 的 6 个静态库（avcodec / avformat / avfilter /
  swscale / swresample / avutil；`avfilter` 提供保调 `atempo`），硬解是 FFmpeg 的
  `h264_mediacodec` / `hevc_mediacodec`（Surface 直出，
  见 `src/media/android_surface.rs`），软解永远兜底。网络协议不裁剪（流式播放要 http/https）。
  许可：`--disable-gpl --disable-version3`，LGPL。libass 是独立的 LGPL/ISC 等组合组件，
  不改变 FFmpeg 的许可。
- **Linux / macOS ASS 字幕（理论接入，未验证）**：与 Windows 同技术栈——`ffmpeg-sys-next`
  在 Linux / macOS 目标额外启用 `avfilter` + `static` feature；`packaging/ffmpeg/build-host.sh`
  用 `--enable-avfilter --enable-libass` 编出 6 个静态库（含 libavfilter.a，旧缓存缺它时会重新编译），
  configure 前用 `pkg-config libass >= 0.11.0` 检查并给出安装提示；`build.rs` 用 `pkg-config libass`
  解析系统 libass 的 `-L/-lass`（Homebrew 前缀不在默认搜索路径时也能找到），动态链接系统 libass。
  前置依赖：Linux `libass-dev` + `pkg-config`；macOS `brew install libass pkg-config`。
  **没有在 Linux / macOS 上实际编译、打包或运行验证**；若报缺库按提示安装系统 libass 后再试。
- **签名**：默认自动生成 `packaging/android/debug.keystore`（口令 `android`），正式发布用
  `--keystore` 或 `TD_ANDROID_KS_PASS` / `TD_ANDROID_KEY_PASS`。
- **暂缺**：双进程（`dual-process`
  在 Android 上不可用，出包时不要开）、SAF 目录 / 文件选择（`src/filedlg.rs` 在 Android 上是桩，
  所有选择框返回「取消」）。

## FFmpeg 运行时（没有外部 exe）

消息/流式视频、音频、字幕、**视频壁纸兜底**与 **WebM 视频贴纸 alpha** 全部走
`ffmpeg-sys-next` 9.1 的进程内 libav*：

| 平台 | 形态 | 由谁提供 |
|---|---|---|
| Windows | 共享 **DLL**（`avcodec-*` / `avformat-*` / `avfilter-*` / `avutil-*` / `swresample-*` / `swscale-*`，保留上游版本号后缀），放在主程序旁 | `fetch-windows.ps1` 调用 MSYS2 里的 `build-windows.sh` 精简编译，并把 6 个运行库 DLL 按原名收进 `packaging/bin/windows-x64/ffmpeg-win-x64/`；`build.rs` 铺进构建目录，`package.ps1` 按前缀从该目录收进发布包 |
| Linux / macOS / Android | 静态库链接进主程序 | `build-host.sh` / `build-android.sh` 按同一白名单自动下载源码并精简编译（Android 仍带 libvpx + MediaCodec；Linux / macOS 带 libavfilter + libass） |

不再下载、查找或启动任何 `ffmpeg.exe`，`package.ps1` 也没有 `-WithFfmpeg` 参数了。
视频壁纸主路径仍是 Windows Media Foundation，打不开时由进程内的 `FFmpegPlayer`
兜底（D3D11VA 硬解优先，失败自动回退软解）。视频贴纸由进程内的 `libvpx-vp9`
一次解完整段再排图集；Windows / Android 的精简构建已包含该解码器。

## Windows

```powershell
powershell -ExecutionPolicy Bypass -File packaging/build-windows.ps1            # 一键构建 + 打包
powershell -ExecutionPolicy Bypass -File packaging/build-windows.ps1 -NoNsis    # 只出绿色版
powershell -ExecutionPolicy Bypass -File packaging/build-windows.ps1 -SkipFfmpeg
```

`build-windows.ps1` 依次做四件事，同样**不需要手动下载 dev 包**（首次需要 MSYS2 MinGW64 工具链）：

1. **FFmpeg 精简共享构建**（头文件 + `.lib` + DLL，`ffmpeg-sys-next` 9.1 必需）：没有 `FFMPEG_DIR` 时调用
   `packaging/ffmpeg/fetch-windows.ps1`；它会在 `target/ffmpeg-win/ffmpeg-minimal-win64-shared` 缺失时
   自动找到 MSYS2 的 `usr/bin/bash.exe`（找不到时用 `MSYS2_BASH` 指定）并运行
   `packaging/ffmpeg/build-windows.sh`，产物齐全后把路径写进 `target/ffmpeg-win/.ffmpeg_dir.txt`。
   需要的 MSYS2 包（`gcc` / `pkgconf` / `nasm` / `libass` / `dav1d` / `libvpx` 等）列在 `build-windows.sh` 头部。
2. **TDLib**：`packaging/bin/windows-<arch>/tdjson.dll` 或 `-TdjsonDir` / `TDJSON_DIR`；
   也可以 `-TdjsonUrl <zip>` 现下。缺了只告警（能构建，但连不上 TDLib）。
3. `cargo build --release`（FFmpeg 的 DLL 目录会临时加进 `PATH`，测试/运行都能找到）。
4. 调 `package.ps1` 出绿色版 zip 与 NSIS 安装版。

低层打包（要求已经 `cargo build` 过、`FFMPEG_DIR` 已就绪）：

```powershell
powershell -ExecutionPolicy Bypass -File packaging/package.ps1
```

产物：

| 文件 | 说明 |
|------|------|
| `dist/tdeeeg-<ver>-windows-x64-portable.zip` | 绿色版，解压即用 |
| `dist/tdeeeg-<ver>-windows-x64-setup.exe` | NSIS 安装版（当前用户安装，无需管理员） |

参数：`-SkipBuild`、`-Profile debug`、`-NoZip`、`-NoNsis`、`-TdjsonDir <dir>`。

出安装版不要求系统安装 NSIS：脚本先在 PATH / Program Files 查找 `makensis.exe`，找不到就从 [tauri-apps/binary-releases](https://github.com/tauri-apps/binary-releases/releases/download/nsis-3.11/nsis-3.11.zip) 下载官方 NSIS 3.11 便携版，SHA1 校验通过后解压到 `target/nsis-3.11/`（ZIP 缓存在 `target/nsis-3.11.zip`），直接用其中的 `makensis.exe`。下载失败或校验不过会报错；不需要 `winget install`。用 `-NoNsis` 可跳过安装版。

**卸载**：安装目录里有 `uninstall.exe`；开始菜单 `tdeeeg` 组里有 `Uninstall tdeeeg`
  快捷方式；「设置 → 应用 → 已安装的应用」里也有 `tdeeeg` 条目（HKCU Uninstall 注册表项）。
  卸载只删安装目录、快捷方式和注册表项，**保留** `%APPDATA%\tdeeeg`（TDLib 数据 / 设置）。

**安装目录可自选**：安装向导第二页（`MUI_PAGE_DIRECTORY`）可以输入或浏览任意目录，默认
`%LOCALAPPDATA%\Programs\tdeeeg`，并记住上次选择（`HKCU\Software\tdeeeg\InstallDir`）；
静默安装用 `/D=<目录>`（必须是最后一个参数、不要加引号）。安装包是**当前用户安装**（不弹 UAC），
所以写不进去的位置（如 `C:\Program Files`）会在离开目录页时被拦下并提示改选可写目录，
不会复制到一半才失败。

## Linux

```bash
packaging/build-linux.sh                  # 一键：宿主 FFmpeg（下载 + 编译）→ cargo build → 出包
packaging/build-linux.sh --skip-ffmpeg    # 复用 target/ffmpeg-host-<版本号>/
packaging/build-linux.sh --no-deb         # 只出绿色版（透传给 package-linux.sh）

packaging/package-linux.sh                # 低层打包（要求 FFMPEG_DIR 已就绪）
```

`build-linux.sh` 先调 `packaging/ffmpeg/build-host.sh`：从 ffmpeg.org 下同版本源码（sha256 固定）
编成**静态库**放到 `target/ffmpeg-host-<版本号>/`（含 libavfilter.a + libass ass 滤镜），再
`export FFMPEG_DIR` 交给打包脚本 —— 发行版的 `libavcodec-dev` 版本对不上 `ffmpeg-sys-next` 9.1，
所以不依赖系统 FFmpeg 包；但 ASS 字幕的 libass 本体是**系统动态库**，需先装 `libass-dev`（Debian/Ubuntu）
或 `libass`（macOS Homebrew），否则 configure 阶段会直接报缺失。Linux / macOS 若 `--skip-ffmpeg`
复用旧的 5 库缓存（缺少 `libavfilter.a`），脚本会明确报错并提示去掉该参数重新编译；不跳过时会自动忽略旧缓存重编。
**该 Linux / macOS 方案为理论接入，本轮未在 Linux / macOS 实际构建 / 运行（H7）。**

产物：

| 文件 | 说明 |
|------|------|
| `dist/tdeeeg-<ver>-linux-<arch>-portable.tar.gz` | 绿色版，解压后跑 `tdeeeg/tdeeeg` |
| `dist/tdeeeg-<ver>-linux-<arch>.deb` | 安装版（`/usr/lib/tdeeeg` + `/usr/bin/tdeeeg` + desktop/icon；`<arch>` 同 tar 包为 `x86_64` / `aarch64`） |

需要 `dpkg-deb`；没有就加 `--no-deb` 只出绿色版。

## macOS

```bash
packaging/build-macos.sh                  # 一键：宿主 FFmpeg（下载 + 编译）→ cargo build → 出包
packaging/build-macos.sh --skip-ffmpeg    # 复用 target/ffmpeg-host-<版本号>/

packaging/package-macos.sh                # 低层打包（要求 FFMPEG_DIR 已就绪）
```

与 Linux 同一套 `packaging/ffmpeg/build-host.sh`（`--enable-static`，不引入运行时 `.so`/`.dylib`）。

> Linux / macOS 这两条一键脚本**未在本仓库的 CI / 实机跑过**（开发机是 Windows），
> 只做了语法检查；第一次在真机跑如果踩到平台差异，按报错补 `build-host.sh` 的 configure 参数。

产物：

| 文件 | 说明 |
|------|------|
| `dist/tdeeeg-<ver>-macos-<arch>.dmg` | 安装镜像（拖进 Applications） |
| `dist/tdeeeg-<ver>-macos-<arch>-portable.tar.gz` | 绿色版（`tdeeeg.app` + README） |

未做开发者签名与公证（notarization 未实现），只做 ad-hoc 签名；`Contents/MacOS/bin/` 下的
辅助可执行文件（`tdeeeg-core`）在整包 `codesign --deep` 之前单独 ad-hoc 签一次（顺序先内后外，
因为 `bin/` 不是标准嵌套代码位置，`--deep` 不保证覆盖）。首次打开需右键 → 打开。

## 原生依赖从哪来

- `tensorflowlite_c`：`crates/langdetect/build.rs` 构建期下载/暂存到 `target/<profile>/bin/`，脚本自动收。
- FFmpeg 运行时：Windows 是 `build.rs` 铺到 `target/<profile>/`、打包时放主程序旁的
  `av*.dll`（精简 shared 构建由 `build-windows.sh` / `fetch-windows.ps1` 准备）；Linux / macOS / Android
  静态链接进主程序（源码由 `build-host.sh` / `build-android.sh` 按白名单编译）。
- `tdjson`：不随仓库分发，放 `packaging/bin/<platform>/<arch>/`（见 `packaging/bin/README.md`），
  或 `TDJSON_DIR` / `-TdjsonDir` 指定。
- `tdeeeg-core`：只有 `cargo build --release --features dual-process` 才产出的辅助进程，
  三个脚本按「存在才收集」处理（Windows `target/<profile>/tdeeeg-core.exe`，Linux / macOS
  `target/release/tdeeeg-core`）；没有时只告警，不影响出包。

缺少可选依赖时脚本只告警，不失败；对应能力在运行时自动降级。

## 更新签名（latest.json）

`packaging/updater/` 保存更新提示验签公钥与 `latest.json` 生成脚本，详见
[`packaging/updater/README.md`](updater/README.md)。`build.yml` 的 publish job 在发布时用
Secrets 中的 `TAURI_SIGNING_PRIVATE_KEY` / `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` 给产物签名并生成
`latest.json`。
