#!/usr/bin/env bash
# tdeeeg Android 打包：arm64-v8a APK（NativeActivity，纯 Rust，APK 里没有 classes.dex）。
#
# 产物：dist/tdeeeg-<版本>-android-<abi>.apk
#
# 用法：
#   packaging/package-android.sh                  # 交叉编译 + 出包（arm64-v8a）
#   packaging/package-android.sh --abi x86_64     # 模拟器
#   packaging/package-android.sh --skip-build     # 复用 target/<triple>/release 里的 .so
#   packaging/package-android.sh --install        # 出包后 adb install -r（需要设备）
#   packaging/package-android.sh --keystore path  # 指定签名库（默认 packaging/android/debug.keystore）
#   packaging/package-android.sh --ffmpeg-dir dir # FFmpeg 静态库目录（默认自动找
#                                                 #   target/ffmpeg-android-<abi>-*）
#
# 一般不用直接跑它：仓库根目录的 `packaging/build-android.sh` 会先下载并交叉编译 FFmpeg，
# 再把 FFMPEG_DIR / CPATH / BINDGEN_EXTRA_CLANG_ARGS 一起传进来。
#
# 环境（都能自动探测；探测不到就报错退出）：
#   ANDROID_NDK_HOME / ANDROID_NDK_ROOT   NDK（r28c 实测；r28 起默认 16KB page 对齐）
#   ANDROID_HOME / ANDROID_SDK_ROOT       SDK（build-tools 里有 aapt2 / zipalign / apksigner）
#   JAVA_HOME                             JDK（apksigner 的 jar 要 java，jar / keytool 也在这）
#   KOTLIN_HOME                           Kotlin 编译器（bin/kotlinc + lib/kotlin-stdlib.jar，
#                                         只用来把 Mini App 面板的 Kotlin 源码编成 classes.dex）
#
# 说明：
# - 只做「本机直接出可装 APK」，不生成 Gradle 工程；要做 AAB 再另说。
# - 方向交给用户 / 设备（android:screenOrientation="user"）：手机竖屏走窄窗单栏，横屏平板两栏。
# - 音视频：FFmpeg 9.1 **静态链接**进 libtdeeeg_lib.so（见 packaging/ffmpeg/build-android.sh），
#   APK 里不需要任何额外运行时 .so；MediaCodec 硬解由 FFmpeg 直接调 NDK 的 AMediaCodec。
# - 音乐的系统媒体控制（MediaSession + MediaStyle 通知 + 媒体前台服务）在 Kotlin 侧实现（MediaPlaybackSession.kt），
#   不引入 androidx / 额外依赖，只用系统框架 API。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
. "$ROOT/packaging/ffmpeg/android-libvpx.sh"

VERSION="$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"
VERSION="${VERSION:-0.3.0-rc3}"
# versionCode 只取数字段；预发布后缀（如 0.3.0-rc3）不进 versionName 的数值计算。
VERSION_NUMERIC="${VERSION%%-*}"
IFS='.' read -r V_MAJOR V_MINOR V_PATCH <<<"$VERSION_NUMERIC"
VERSION_CODE=$(( ${V_MAJOR:-0} * 10000 + ${V_MINOR:-0} * 100 + ${V_PATCH:-0} ))
[ "$VERSION_CODE" -gt 0 ] || VERSION_CODE=1

ABI="arm64-v8a"
# 最低 API level：clang 目标三元组与 bindgen 的 --target 都要带它。
API="${API:-26}"
SKIP_BUILD=0
DO_INSTALL=0
KEYSTORE=""
KEYSTORE_EXPLICIT=0
FFMPEG_DIR_ARG=""
while [ $# -gt 0 ]; do
  case "$1" in
    --abi) ABI="${2:?--abi 需要一个 ABI：arm64-v8a / armeabi-v7a / x86_64 / x86}"; shift 2 ;;
    --skip-build) SKIP_BUILD=1; shift ;;
    --install) DO_INSTALL=1; shift ;;
    --keystore) KEYSTORE="${2:?--keystore 需要一个路径}"; KEYSTORE_EXPLICIT=1; shift 2 ;;
    --ffmpeg-dir) FFMPEG_DIR_ARG="${2:?--ffmpeg-dir 需要一个目录}"; shift 2 ;;
    -h|--help) sed -n '2,28p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

case "$ABI" in
  arm64-v8a)   TRIPLE=aarch64-linux-android      ; SYSROOT_LIBDIR=aarch64-linux-android ;;
  armeabi-v7a) TRIPLE=armv7-linux-androideabi    ; SYSROOT_LIBDIR=arm-linux-androideabi ;;
  x86_64)      TRIPLE=x86_64-linux-android       ; SYSROOT_LIBDIR=x86_64-linux-android ;;
  x86)         TRIPLE=i686-linux-android         ; SYSROOT_LIBDIR=i686-linux-android ;;
  *) echo "不支持的 ABI：$ABI" >&2; exit 2 ;;
esac

# ── 工具链探测 ───────────────────────────────────────────────
# pick_dir <标记文件> <候选目录...>：命中「目录存在且含标记文件」的第一个候选。
pick_dir() {
  local marker="$1"; shift
  local candidate
  for candidate in "$@"; do
    if [ -n "$candidate" ] && [ -d "$candidate" ] && [ -e "$candidate/$marker" ]; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done
  return 1
}

NDK="$(pick_dir source.properties \
        "${ANDROID_NDK_HOME:-}" "${ANDROID_NDK_ROOT:-}" "${ANDROID_NDK:-}" \
        /d/AndroidToolchain/ndk/android-ndk-* \
        "${HOME:-/nonexistent}/Android/Sdk/ndk/"* \
        "/c/Users/${USER:-none}/AppData/Local/Android/Sdk/ndk/"*)" || true
SDK="$(pick_dir build-tools \
        "${ANDROID_HOME:-}" "${ANDROID_SDK_ROOT:-}" \
        /d/AndroidToolchain/tgsstudio/sdk \
        "${HOME:-/nonexistent}/Android/Sdk" \
        "/c/Users/${USER:-none}/AppData/Local/Android/Sdk")" || true
JDK="$(pick_dir bin/keytool \
        "${JAVA_HOME:-}" \
        /d/AndroidToolchain/tgsstudio/jdk \
        "/c/Program Files/Java/jdk"*)" || true
KOTLIN_HOME="$(pick_dir lib/kotlin-stdlib.jar \
        "${KOTLIN_HOME:-}" \
        /d/AndroidToolchain/kotlin \
        "/c/Program Files/Kotlin" \
        "/c/Program Files/Android/Android Studio/plugins/Kotlin/kotlinc" \
        "/d/Android/Android Studio/plugins/Kotlin/kotlinc" \
        /d/JetBrains/*/plugins/Kotlin/kotlinc \
        "/c/Program Files/JetBrains/"*/plugins/Kotlin/kotlinc \
        "${HOME:-/nonexistent}/.sdkman/candidates/kotlin/current" \
        /d/Scoop/apps/kotlin/current \
        "/c/Users/${USER:-none}/scoop/apps/kotlin/current")" || true
if [ -z "${KOTLIN_HOME:-}" ] && command -v kotlinc >/dev/null 2>&1; then
  KOTLIN_HOME="$(cd "$(dirname "$(command -v kotlinc)")/.." && pwd)"
fi

[ -n "${NDK:-}" ] || { echo "找不到 NDK：设置 ANDROID_NDK_HOME" >&2; exit 1; }
[ -n "${SDK:-}" ] || { echo "找不到 Android SDK：设置 ANDROID_HOME" >&2; exit 1; }
[ -n "${JDK:-}" ] || { echo "找不到 JDK：设置 JAVA_HOME" >&2; exit 1; }
[ -n "${KOTLIN_HOME:-}" ] || { echo "找不到 Kotlin 编译器：设置 KOTLIN_HOME（需含 bin/kotlinc 与 lib/kotlin-stdlib.jar）" >&2; exit 1; }

BUILD_TOOLS="$(ls -1d "$SDK"/build-tools/* 2>/dev/null | sort -V | tail -1)"
PLATFORMS=""
while IFS= read -r candidate; do
  if [ -f "$candidate/android.jar" ]; then
    PLATFORMS="$candidate"
    break
  fi
done < <(ls -1d "$SDK"/platforms/android-* 2>/dev/null | sort -Vr)
PLATFORM_JAR="$PLATFORMS/android.jar"
[ -f "$PLATFORM_JAR" ] || { echo "缺少 ${PLATFORM_JAR}（sdkmanager 装 platforms;android-35）" >&2; exit 1; }

# 兼容 Windows 的 .exe 后缀
exe() {
  if [ -x "$1.exe" ]; then printf '%s\n' "$1.exe"; else printf '%s\n' "$1"; fi
}

# kotlinc / clang / bindgen 是原生 Windows 程序，不认 MSYS 的 /d/... 路径：转成 D:/...。
win_path() {
  if command -v cygpath >/dev/null 2>&1; then
    cygpath -m "$1"
  else
    case "$1" in
      /[a-zA-Z]/*) printf "%s:/%s" "${1:1:1}" "${1:3}" ;;
      *) printf "%s" "$1" ;;
    esac
  fi
}

# Git Bash 里 `cargo` 可能解析到 Linux ELF 版本的 ~/.cargo/bin/cargo（会报 Exec format error），
# 优先用 cargo.exe。
CARGO_BIN="$(command -v cargo.exe 2>/dev/null || command -v cargo)"
AAPT2="$(exe "$BUILD_TOOLS/aapt2")"
ZIPALIGN="$(exe "$BUILD_TOOLS/zipalign")"
JAVA="$(exe "$JDK/bin/java")"
JAR="$(exe "$JDK/bin/jar")"
KEYTOOL="$(exe "$JDK/bin/keytool")"
APKSIGNER_JAR="$BUILD_TOOLS/lib/apksigner.jar"
LLVM_STRIP="$(ls -1 "$NDK"/toolchains/llvm/prebuilt/*/bin/llvm-strip* 2>/dev/null | head -1)" || true

echo "==> NDK  $NDK"
echo "==> SDK  $SDK"
echo "==> JDK  $JDK"
echo "==> Kotlin $KOTLIN_HOME"
echo "==> 目标 $ABI ($TRIPLE)，版本 $VERSION ($VERSION_CODE)"

# ── 1. 交叉编译 cdylib ───────────────────────────────────────
DIST="$ROOT/dist"
STAGE="$DIST/.android-$ABI"
rm -rf "$STAGE"
mkdir -p "$STAGE/lib/$ABI" "$STAGE/work"

# FFmpeg 静态库 + 给 ffmpeg-sys-next 的 bindgen 参数：不传就自动找 build-android.sh 的产物。
if [ -z "$FFMPEG_DIR_ARG" ]; then
  FFMPEG_DIR_ARG="${FFMPEG_DIR:-}"
fi
if [ -z "$FFMPEG_DIR_ARG" ]; then
  # 目录名用 FFmpeg 的架构名（arm64 / armv7 / x86_64），不是 APK 的 ABI 名。
  FFMPEG_DIR_ARG="$(ls -1d "$ROOT"/target/ffmpeg-android-* 2>/dev/null | sort -V | tail -1 || true)"
fi
if [ -n "$FFMPEG_DIR_ARG" ] && [ -f "$FFMPEG_DIR_ARG/lib/libavcodec.a" ]; then
  export FFMPEG_DIR="$FFMPEG_DIR_ARG"
  LLVM_PREBUILT="$(ls -d "$NDK"/toolchains/llvm/prebuilt/* 2>/dev/null | head -1)"
  CLANG_INC="$(ls -d "$LLVM_PREBUILT"/lib/clang/*/include 2>/dev/null | sort -V | tail -1)"
  BINDGEN_RESOURCE_ARGS=""
  if [ -n "${CLANG_INC:-}" ]; then
    # Only bindgen (libclang) should see Clang's resource headers. A global CPATH leaks
    # them into host build scripts (e.g. ring's C compile for ureq in a build-dependency),
    # mixing NDK headers with /usr/include and breaking the host compiler.
    BINDGEN_RESOURCE_ARGS=" -isystem $(win_path "$CLANG_INC")"
  fi
  unset CPATH
  if [ -n "${LLVM_PREBUILT:-}" ]; then
    export BINDGEN_EXTRA_CLANG_ARGS="${BINDGEN_EXTRA_CLANG_ARGS:---sysroot=$(win_path "$LLVM_PREBUILT/sysroot") --target=$TRIPLE$API}${BINDGEN_RESOURCE_ARGS}"
  fi
  echo "==> FFmpeg 静态库：$FFMPEG_DIR"
  if ! ffmpeg_android_has_libvpx_vp9 "$FFMPEG_DIR"; then
    echo "!! FFmpeg 静态库缺少 libvpx-vp9 解码器；直接打包会让 Android WebM 贴纸停在静态缩略图。" >&2
    echo "   请用 packaging/build-android.sh（不要 --skip-ffmpeg）重建 FFmpeg，或对现有前缀运行 packaging/ffmpeg/build-android.sh --force。" >&2
    exit 1
  fi
else
  echo "==> 没找到 FFmpeg 静态库，ffmpeg-sys-next 可能编译失败（先跑 packaging/build-android.sh）" >&2
fi

SO_SRC="target/$TRIPLE/release/libtdeeeg_lib.so"
if [ "$SKIP_BUILD" = 0 ]; then
  command -v cargo-ndk >/dev/null 2>&1 || {
    echo "需要 cargo-ndk：cargo install cargo-ndk" >&2
    exit 1
  }
  echo "==> cargo ndk -t $ABI build --release --lib -p tdeeeg"
  if [ -n "${BINDGEN_EXTRA_CLANG_ARGS:-}" ]; then
    # cargo-ndk 4.1.2 会写入 BINDGEN_EXTRA_CLANG_ARGS_<下划线 triple>（只有 sysroot + -I，
    # 不含 Clang 资源头），而 bindgen 优先读目标专属变量，导致 NDK stdint.h 找不到 stddef.h。
    # 用 env(1) 再传一份连字符 triple 的键：bindgen 查得比下划线键更早，资源头 -isystem 才生效。
    ANDROID_NDK_HOME="$NDK" ANDROID_HOME="$SDK" \
      env "BINDGEN_EXTRA_CLANG_ARGS_$TRIPLE=$BINDGEN_EXTRA_CLANG_ARGS" \
      "$CARGO_BIN" ndk -t "$ABI" -P "$API" build --release --lib -p tdeeeg
  else
    ANDROID_NDK_HOME="$NDK" ANDROID_HOME="$SDK" \
      "$CARGO_BIN" ndk -t "$ABI" -P "$API" build --release --lib -p tdeeeg
  fi
fi
[ -f "$SO_SRC" ] || { echo "缺少 ${SO_SRC}；去掉 --skip-build 重试" >&2; exit 1; }

cp "$SO_SRC" "$STAGE/lib/$ABI/libtdeeeg_lib.so"
if [ -n "${LLVM_STRIP:-}" ] && [ -x "$LLVM_STRIP" ]; then
  "$LLVM_STRIP" --strip-unneeded "$STAGE/lib/$ABI/libtdeeeg_lib.so" || true
fi
echo "    lib/$ABI/libtdeeeg_lib.so  <- $SO_SRC"

# ── 2. 原生依赖 ──────────────────────────────────────────────
# libtdjson.so 必需；它是 shared 链接，三个依赖库必须放在同一个 lib/<abi>/ 目录。
TDJSON_DIR="${TDJSON_DIR:-}"
copy_so() { # copy_so <文件名> <必需1|可选0> <候选路径...>
  local name="$1" required="$2"; shift 2
  local candidate
  for candidate in "$@"; do
    if [ -n "$candidate" ] && [ -f "$candidate" ]; then
      cp "$candidate" "$STAGE/lib/$ABI/$name"
      echo "    lib/$ABI/$name  <- $candidate"
      return 0
    fi
  done
  if [ "$required" = 1 ]; then
    echo "缺少 ${name}：放到 packaging/bin/android-$ABI/ 或设 TDJSON_DIR" >&2
    exit 1
  fi
  echo "    WARN 缺少 ${name}（相关功能会降级）" >&2
  return 1
}

copy_so libtdjson.so 1 \
  "${TDJSON_DIR}/libtdjson.so" \
  "packaging/bin/android-$ABI/libtdjson.so" || true
copy_so libc++_shared.so 1 \
  "${TDJSON_DIR}/libc++_shared.so" \
  "packaging/bin/android-$ABI/libc++_shared.so" || true
copy_so libcrypto.so 1 \
  "${TDJSON_DIR}/libcrypto.so" \
  "packaging/bin/android-$ABI/libcrypto.so" || true
copy_so libssl.so 1 \
  "${TDJSON_DIR}/libssl.so" \
  "packaging/bin/android-$ABI/libssl.so" || true
# ASS 字幕：安卓与 Windows 一样用 libass（0.17.3，自包含动态库，Maven 固定版本自动下载）。
bash packaging/android/fetch-libass.sh "$ABI"
copy_so libass.so 1 \
  "packaging/bin/android-$ABI/libass.so" || true
# 语言识别运行时（LiteRT 的 C API 库）：缺了只是语言识别降级，不影响启动。
copy_so libLiteRt.so 0 "crates/langdetect/vendor/android-$ABI/libLiteRt.so" || true
# libz / liblog / libdl / libm 由系统提供，不要打包。

# ── 2.5 音视频运行时（无需额外文件）──────────
# 视频/音频解码使用静态链接进 libtdeeeg_lib.so 的 FFmpeg
# （见 packaging/ffmpeg/build-android.sh 与 cargo ndk 的链接步骤），
# APK 不需要 libgstreamer*.so / libgst*.so 或外部 ffmpeg 库。
# （ASS 字幕用的 libass.so 已在上面原生依赖段单独收集。）
# 清理旧版本可能残留在暂存目录里的 GStreamer 运行时。
rm -f "$STAGE/lib/$ABI"/libgstreamer_android.so "$STAGE/lib/$ABI"/libgst*.so
echo "    lib/$ABI/  <- 音视频解码已静态链接进主 .so（无需额外运行时）"

# ── 3. 资源 + 清单 ───────────────────────────────────────────
# 资源不编进 .so：仓库 assets/ 整份拷进 APK 的 assets/，运行时由
# src/assets.rs 通过 AAssetManager 读取（key 与桌面完全一致，都以 assets/ 开头）。
# ── 3.5 Kotlin 胶水（Mini App 面板）→ classes.dex ──────────────
# 只有极少量 Kotlin（android.webkit.WebView 必须由 Java/Kotlin 侧持有），用 Kotlin 编译器 + d8
# 打成 classes.dex；不引入 Gradle / androidx。系统里没有 Kotlin 运行时，kotlin-stdlib
# 必须和业务类一起 dex 进 APK（dex 约 +1.4 MB）。
KOTLIN_COMPILER_JAR="$KOTLIN_HOME/lib/kotlin-compiler.jar"
KOTLIN_STDLIB="$KOTLIN_HOME/lib/kotlin-stdlib.jar"
[ -f "$KOTLIN_COMPILER_JAR" ] || {
  echo "缺少 ${KOTLIN_COMPILER_JAR}：KOTLIN_HOME 不是完整的 Kotlin 编译器发行版" >&2
  exit 1
}
[ -f "$KOTLIN_STDLIB" ] || {
  echo "缺少 ${KOTLIN_STDLIB}：KOTLIN_HOME 不是完整的 Kotlin 编译器发行版" >&2
  exit 1
}
D8_JAR="$BUILD_TOOLS/lib/d8.jar"
mkdir -p "$STAGE/work/classes" "$STAGE/work/dex"
# 直接调 Java 里的 K2JVMCompiler，绕开 Android Studio 自带 kotlinc.bat 对含空格路径的
# 解析问题；classpath / 输出目录都用 win_path 转成 Windows 形式。
export PATH="$(dirname "$JAVA"):$PATH"
KOTLIN_SOURCES=()
while IFS= read -r source; do
  KOTLIN_SOURCES+=("$(win_path "$source")")
done < <(find packaging/android/kotlin -name "*.kt")
case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*) CLASSPATH_SEP=';' ;;
  *) CLASSPATH_SEP=':' ;;
esac
"$JAVA" -cp "$(win_path "$KOTLIN_COMPILER_JAR")" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler \
  -classpath "$(win_path "$PLATFORM_JAR")${CLASSPATH_SEP}$(win_path "$STAGE/work/classes")" -jvm-target 1.8 \
  -d "$(win_path "$STAGE/work/classes")" "${KOTLIN_SOURCES[@]}"
"$JAVA" -cp "$D8_JAR" com.android.tools.r8.D8 --min-api 26 --lib "$PLATFORM_JAR" \
  --output "$STAGE/work/dex" $(find "$STAGE/work/classes" -name '*.class') "$KOTLIN_STDLIB"
echo "    classes.dex  <- packaging/android/kotlin（Mini App 面板）+ kotlin-stdlib"

# APK 的 assets/ 内容（-A 指向的目录里的东西会原样成为 assets/ 的第一层）
mkdir -p "$STAGE/assets"
if [ ! -d "$ROOT/assets" ]; then
  echo "缺少资源目录 $ROOT/assets" >&2
  exit 1
fi
cp -a "$ROOT/assets/." "$STAGE/assets/"
cp "$ROOT/packaging/android/assets/THIRD-PARTY-NOTICES.txt" "$STAGE/assets/THIRD-PARTY-NOTICES.txt"
echo "    assets/  <- assets（图标 / 字体 / TGS / shader / 模型 / 语言包）"

BASE_APK="$STAGE/work/base.apk"
# 资源（图标等）：aapt2 先编译成 .flat，再在 link 时一起链进去
mkdir -p "$STAGE/work/res"
"$AAPT2" compile --dir packaging/android/res -o "$STAGE/work/res"
"$AAPT2" link \
  $(find "$STAGE/work/res" -name '*.flat' | tr '\n' ' ') \
  -o "$BASE_APK" \
  -I "$PLATFORM_JAR" \
  --manifest packaging/android/AndroidManifest.xml \
  --min-sdk-version 26 \
  --target-sdk-version 35 \
  --version-code "$VERSION_CODE" \
  --version-name "$VERSION" \
  --auto-add-overlay

# ── 4. 塞进 .so（aapt2 不负责 lib/ 目录）────────────────────
"$JAR" --update --file "$BASE_APK" -C "$STAGE" "lib/$ABI"
# assets 不能用 aapt2 的 -A：Windows 上 aapt2 会把子目录分隔符写成反斜杠
# （assets/ai\x.svg），Android 侧按 assets/ai/x.svg 找不到，解包工具也显示成文件名。
# jar 写的条目名是正斜杠（已实测），和桌面布局一致。
"$JAR" --update --file "$BASE_APK" -C "$STAGE" assets
"$JAR" --update --file "$BASE_APK" -C "$STAGE/work/dex" classes.dex

# ── 5. 对齐 + 签名 ───────────────────────────────────────────
ALIGNED_APK="$STAGE/work/aligned.apk"
"$ZIPALIGN" -f -p 4 "$BASE_APK" "$ALIGNED_APK"

KEYSTORE="${KEYSTORE:-packaging/android/debug.keystore}"
if [ ! -f "$KEYSTORE" ]; then
  if [ "$KEYSTORE_EXPLICIT" = 1 ]; then
    echo "指定的签名库不存在：${KEYSTORE}" >&2
    exit 1
  fi
  echo "==> 生成调试签名库 ${KEYSTORE}（正式发布请换成自己的 keystore）"
  "$KEYTOOL" -genkeypair -keystore "$KEYSTORE" -storepass android -keypass android \
    -alias androiddebugkey -keyalg RSA -keysize 2048 -validity 10000 \
    -dname "CN=Android Debug,O=Android,C=US" >/dev/null 2>&1
fi

OUT_APK="$DIST/tdeeeg-$VERSION-android-$ABI.apk"
KS_ALIAS_ARGS=()
if [ -n "${TD_ANDROID_KEY_ALIAS:-}" ]; then
  KS_ALIAS_ARGS+=(--ks-key-alias "$TD_ANDROID_KEY_ALIAS")
fi
"$JAVA" -jar "$APKSIGNER_JAR" sign \
  --ks "$KEYSTORE" \
  "${KS_ALIAS_ARGS[@]+"${KS_ALIAS_ARGS[@]}"}" \
  --ks-pass "${TD_ANDROID_KS_PASS:-pass:android}" \
  --key-pass "${TD_ANDROID_KEY_PASS:-pass:android}" \
  --out "$OUT_APK" "$ALIGNED_APK"
"$JAVA" -jar "$APKSIGNER_JAR" verify "$OUT_APK" >/dev/null

# ── 6. 可选安装 ──────────────────────────────────────────────
if [ "$DO_INSTALL" = 1 ]; then
  command -v adb >/dev/null 2>&1 || { echo "找不到 adb（platform-tools）" >&2; exit 1; }
  adb install -r "$OUT_APK"
fi

SIZE="$(du -h "$OUT_APK" | cut -f1)"
echo
echo "==> 完成：${OUT_APK}（${SIZE}）"
echo "    安装：adb install -r $OUT_APK"
echo "    音视频：FFmpeg 已静态链接进 libtdeeeg_lib.so（MediaCodec 硬解优先，软解兜底）"
echo "    注意：手机竖屏走窄窗单栏（<640pt），横屏平板保持两栏；音乐的系统媒体会话由 MediaSession + 前台服务提供。"
