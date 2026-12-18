# packaging/bin

本机原生依赖的暂存目录（不入库）。打包脚本按平台子目录查找：

    packaging/bin/windows-x64/tdjson.dll        # Windows x64
    packaging/bin/windows-arm64/tdjson.dll
    packaging/bin/linux-x86_64/libtdjson.so
    packaging/bin/linux-aarch64/libtdjson.so
    packaging/bin/macos-arm64/libtdjson.dylib
    packaging/bin/android-arm64-v8a/libtdjson.so  # TDLib v1.8.70（见同目录 VERSION.json）

Android 的 tdjson 是 shared 链接，**四个 .so 必须一起进 APK 的 jniLibs/<abi>/**，
且互相在同一目录（libtdjson.so 的 DT_NEEDED）：

    libtdjson.so        TDLib（td_json_client_* C API）
    libc++_shared.so    NDK C++ 运行时
    libcrypto.so        OpenSSL（构建时静态以外的部分）
    libssl.so           OpenSSL
    # libz.so 由 Android 系统提供（NDK sysroot stub），不要打包

安卓 ASS 字幕另需 `packaging/bin/android-<abi>/libass.so`：不需要手动放，
`bash packaging/android/fetch-libass.sh <abi>`（`build-android.sh` / `package-android.sh`
会自动调用）从 Maven Central 固定版本 `io.github.peerless2012:ass:0.5.1` 的 AAR 里提取
自包含 libass 共享库，校验固定 sha256；它只依赖系统 libz/libm/libdl/libc。

TDLib 的 shared library 不随本仓库分发（体积大、且要跟 TDLib 版本对齐）。**由使用者自己提供，
放到上面列出的指定位置**（`packaging/bin/<platform>/<arch>/`）——`build.rs` 只认这一处
（`stage_tdjson`）；缺了只告警（`cargo run` 仍可启动，
但连不上 TDLib）。`package.ps1 -TdjsonDir <dir>` / `TDJSON_DIR` 只作为显式覆盖保留。

目前项目里已就位（不入库）：

- Windows x64：`packaging/bin/windows-x64/tdjson.dll`
- Android arm64-v8a：`packaging/bin/android-arm64-v8a/{libtdjson,libc++_shared,libcrypto,libssl}.so`
- Linux / macOS：尚未提供（放 `packaging/bin/linux-x86_64/`、`packaging/bin/macos-arm64/` 等）

GitHub Actions（`.github/workflows/build.yml`）不靠本地文件：`tdlib` job 用
`TDLIB_TAG`（当前 `TDLib-v1.8.70`）从 `CatMoeCircle/Fuyu-Bot` 下载已发布的预构建资产，
按该 release 的 `SHA256SUMS` 校验（当前版本已有预构建，不需要自建）。

落位仍是上面的目录结构（Windows / Android 的资产名沿用 Fuyu-Bot 加载器的契约名），并写
`VERSION.json`（版本 / commit / 来源 / 运行时依赖），存成缓存 `tdlib-v<版本>-<platform>-<arch>`。
要换 TDLib 版本：改 `build.yml` env 里的 `TDLIB_VERSION` / `TDLIB_TAG` 及矩阵里的资产名。

FFmpeg 在 Actions 里同样只缓存二进制：Linux / macOS / Android 的静态库，以及 Windows 的
`packaging/bin/windows-x64/ffmpeg-win-x64/`（6 个运行库 DLL，保留上游带版本号的原名；没有 exe）。

缺少 tdjson 时脚本只告警不失败：发布包仍能启动，但主界面连不上 TDLib（示例数据版本是单独的开发构建，不会进发布包）。
`tensorflowlite_c.dll` / `libtensorflowlite_c.so` / `.dylib` 会从
`crates/langdetect/vendor/` 或 `target/<profile>/bin/` 自动收集，一般不用手动放。

Android 的语言识别运行时是 LiteRT 的 `libLiteRt.so`（从 `com.google.ai.edge.litert:litert`
AAR 的 `jni/arm64-v8a/` 抠出来，导出完整的经典 TFLite C API，C++ 运行时已静态链入），
按 ABI 放在 `crates/langdetect/vendor/android-arm64-v8a/libLiteRt.so`，打包时进 `jniLibs`。
缺失只让语言识别降级为 `undetected`，不影响其它功能。
