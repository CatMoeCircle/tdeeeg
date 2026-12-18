# tdeeeg GitHub Actions 构建

| 文件 | 作用 |
|---|---|
| [`build.yml`](build.yml) | 全平台构建 + 测试 + 打包：推 main / PR / 手动触发 |
| [`ci.yml`](ci.yml) | 原有 CI：三平台 check / build / test（不含打包） |

## 触发器

`build.yml` 一条工作流包含全部 job，PR 触发器也写在同一份文件里（GitHub 按该 commit 自己的
workflow 文件判定 PR 触发）。不要拆成同名的第二条工作流：同名运行会被合并，checkout 到哪一份
文件取决于 GitHub，改得少的那份会让改动看似不生效。

## TDLib

从 `CatMoeCircle/Fuyu-Bot` 的 `TDLib-v<版本>` release（当前 `TDLIB_TAG: TDLib-v1.8.70`）取资产，
按同 release 的 `SHA256SUMS` 校验后落 `packaging/bin/<platform>/<arch>/`（tdjson + 运行时依赖 +
`VERSION.json`），再缓存成 `tdlib-v<版本>-<pkg>`。平台目录：`windows-x86_64`、`linux-x86_64`、
`linux-aarch64`、`macos-arm64`、`android-arm64-v8a`。

换版本：改 env 里的 `TDLIB_VERSION` 与 `TDLIB_TAG`，以及 `tdlib` 矩阵里对应的资产名（`asset` / `files`）。
`TDLIB_COMMIT` 只记录在 `VERSION.json` 里。

## FFmpeg（只有二进制）

- Linux / macOS / Android：仓库脚本从 ffmpeg-9.1 源码现编静态库，缓存 `target/ffmpeg-host-91/{lib,.ffmpeg-host}`
  与 `target/ffmpeg-android-arm64-91/{lib,include}`。
- Windows：BtbN 9.1 lgpl 共享包现下（sha256 固定在 env `BTBN_SHA256`），`fetch-windows.ps1` 把 6 个运行库
  DLL 按**上游带版本号的原名**（`avcodec-*.dll` …）收进 `packaging/bin/windows-x64/ffmpeg-win-x64/`，
  只缓存这个目录；`package.ps1` 从那里收进 exe 同级。不存在外部 `ffmpeg.exe`。
- 源码一律不缓存。

## 产物

| 目标 | 产物 |
|---|---|
| `windows-x86_64` | `tdeeeg-<ver>-windows-x64-portable.zip`、`tdeeeg-<ver>-windows-x64-setup.exe` |
| `linux-x86_64` / `linux-aarch64` | `tdeeeg-<ver>-linux-<arch>-portable.tar.gz`、`tdeeeg_<ver>_<debarch>.deb` |
| `macos-aarch64` | `tdeeeg-<ver>-macos-arm64.dmg`、`tdeeeg-<ver>-macos-arm64-portable.tar.gz` |
| `android-arm64-v8a` | `tdeeeg-<ver>-android-arm64-v8a.apk` |

凭据 `TG_API_ID` / `TG_API_HASH` 从仓库 secrets 取，缺失时 `build.rs` 只告警。
