# tdeeeg GitHub Actions

| 文件 | 作用 |
|---|---|
| [`ci.yml`](ci.yml) | 提交 / PR 的三平台编译检查与 Linux 单测，不打包、不发布 |
| [`build.yml`](build.yml) | 手动触发的全平台构建、打包与发布（`workflow_dispatch`） |
| [`tdlib.yml`](tdlib.yml) | 被 `build.yml` 调用：按填写的 TDLib commit 从源码构建五个平台 |

## 触发

- `ci.yml`：push `main`、`pull_request`、手动触发。共三类 job：`ffmpeg`（三平台缓存）、
  `check`（三平台 × 默认 / dual-process 编译 + IPC crate 单测）、`test`（Linux 根包单测 + IPC 冒烟）。
- `build.yml`：**只有 `workflow_dispatch`**，提交和 PR 不会触发。
  - `tdlib_commit`（必填）：40 位十六进制 commit SHA，默认 `c8828d50...`（TDLib 1.8.70 正式版）。
  - `publish`：在所选 tag 上创建 GitHub Release；不勾选只出 artifact。
  - 通过 CLI / REST 触发时，布尔输入可能以字符串 `"true"` 到达；publish job 同时接受布尔与字符串形态，并只为其授予 `contents: write`（下载 artifact 另需 `actions: read`）。
  - publish job 的 `if` 显式带 `always() && !cancelled()`：走预构建 TDLib 时 `tdlib-custom` 会被跳过，隐式 `success()` 会沿依赖链把 publish 一并跳过（rc / rc2 两次发布均因此没跑 publish job）；`needs.build.result == 'success'` 保证只有构建成功才发布。

## TDLib

- `tdlib_commit` 等于 `TDLIB_COMMIT`（默认值）时，`tdlib-prebuilt` 下载
  `CatMoeCircle/Fuyu-Bot` 的 `TDLib-v1.8.70` 预构建，按同 release 的 `SHA256SUMS` 校验。
- 其它 commit 走 `tdlib.yml`：下载 Fuyu-Bot 固定提交里的 TDLib 构建脚本，从
  `tdlib/td` 的该 commit 源码构建 Windows / Linux / macOS / Android 五套 `tdjson`。
- 两条路径都产出 `tdlib-binaries/<pkg>/`，由 `build` job 展开到 `packaging/bin/`。
- 换默认版本：改 `build.yml` 的 `TDLIB_VERSION`、`TDLIB_BASE`、`TDLIB_COMMIT`、`tdlib-prebuilt`
  里的资产名与 `tdlib.yml` 矩阵中的资产名。

## FFmpeg（只有二进制）

- 三平台共用 `packaging/ffmpeg/minimal.sh` 的组件白名单（`--disable-everything`）。
- Linux / macOS / Android：从 ffmpeg-9.1 源码现编精简静态库，缓存 `target/ffmpeg-host-91/{lib,include,.ffmpeg-host}`
  与 `target/ffmpeg-android-arm64-91/{lib,include}`。
- Windows：MSYS2 MinGW64 里 `build-windows.sh` 编精简 shared DLL，`fetch-windows.ps1` 把 6 个运行库 DLL
  收进 `packaging/bin/windows-x64/ffmpeg-win-x64/`；缓存 `target/ffmpeg-win/ffmpeg-minimal-win64-shared` + 该目录。
- 源码一律不缓存，不发布 `ffmpeg.exe`。

## 产物

| 目标 | 产物 |
|---|---|
| `windows-x86_64` | `tdeeeg-<ver>-windows-x64-portable.zip`、`tdeeeg-<ver>-windows-x64-setup.exe` |
| `linux-x86_64` / `linux-aarch64` | `tdeeeg-<ver>-linux-<arch>-portable.tar.gz`、`tdeeeg-<ver>-linux-<arch>.deb` |
| `macos-aarch64` | `tdeeeg-<ver>-macos-arm64.dmg`、`tdeeeg-<ver>-macos-arm64-portable.tar.gz` |
| `android-arm64-v8a` | `tdeeeg-<ver>-android-arm64-v8a.apk` |

凭据 `TG_API_ID` / `TG_API_HASH` 从仓库 secrets 取，缺失时 `build.rs` 只告警。

## 更新签名与 latest.json

- publish job 在 tag 发布时安装 tauri-cli 2.11.5 的 `signer sign`，对全部平台产物签名并生成
  `latest.json`（Tauri updater 格式：`version` / `notes` / `pub_date` / `platforms.<target>.{signature,url}`），
  随 Release 资产一起上传。
- 公钥在 `packaging/updater/tdeeeg-updater.pub`；私钥与密码从仓库 Secrets
  `TAURI_SIGNING_PRIVATE_KEY` / `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` 读取。
- Android 发布签名：`ANDROID_KEYSTORE_BASE64`（keystore 的 base64）、`ANDROID_KEYSTORE_PASSWORD`、
  `ANDROID_KEY_PASSWORD`、`ANDROID_KEY_ALIAS`；打包步骤解码到 `$RUNNER_TEMP` 后传给
  `packaging/build-android.sh --keystore`。
