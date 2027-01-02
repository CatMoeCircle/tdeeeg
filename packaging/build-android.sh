#!/usr/bin/env bash
# 一键构建安卓 APK：FFmpeg 下载 + 交叉编译 → 依赖检查 → cargo ndk → 出 APK。
#
# 用法（在仓库根目录，Git Bash / WSL / Linux / macOS 都可以）：
#   bash packaging/build-android.sh                  # 全流程（首次会下载并编译 FFmpeg）
#   bash packaging/build-android.sh --skip-ffmpeg    # 复用已有 FFmpeg 静态库
#   bash packaging/build-android.sh --abi x86_64     # 模拟器
#   bash packaging/build-android.sh --install        # 出包后直接 adb install -r
#   bash packaging/build-android.sh --keystore path  # 指定 APK 签名库（透传 package-android.sh）
#   bash packaging/build-android.sh --force-ffmpeg   # 强制重新编译 FFmpeg
#
# 环境（都能自动探测；探测不到就报错退出）：
#   ANDROID_NDK_HOME / ANDROID_NDK / NDK   NDK（默认探测 /d/AndroidToolchain/ndk/android-ndk-r28c）
#   ANDROID_HOME / ANDROID_SDK_ROOT        SDK（build-tools 里有 aapt2 / zipalign / apksigner）
#   JAVA_HOME                              JDK（apksigner / kotlinc 都用它）
#   KOTLIN_HOME                            Kotlin 编译器（Mini App 面板的 classes.dex）
#   FFMPEG_DIR                             已有 FFmpeg 静态库目录（不传就现编）
#   FFMPEG_VERSION                         FFmpeg 版本（默认 9.1，必须等于 ffmpeg-sys-next 主次版本）
#   TDJSON_DIR                             TDLib 的 .so 目录（默认 packaging/bin/android-<abi>/）
#
# 产物：dist/tdeeeg-<版本>-android-<abi>.apk
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
. "$ROOT/packaging/ffmpeg/android-libvpx.sh"

ABI="arm64-v8a"
SKIP_FFMPEG=0
FORCE_FFMPEG=0
PASSTHRU=()

while [ $# -gt 0 ]; do
  case "$1" in
    --skip-ffmpeg) SKIP_FFMPEG=1; shift ;;
    --force-ffmpeg) FORCE_FFMPEG=1; shift ;;
    --ffmpeg-dir) FFMPEG_DIR="${2:?--ffmpeg-dir 需要目录}"; shift 2 ;;
    --abi) ABI="${2:?--abi 需要 ABI}"; PASSTHRU+=("--abi" "$2"); shift 2 ;;
    --keystore) PASSTHRU+=("--keystore" "${2:?--keystore 需要路径}"); shift 2 ;;
    --install|--skip-build) PASSTHRU+=("$1"); shift ;;
    -h|--help) sed -n '2,26p' "${BASH_SOURCE[0]}"; exit 0 ;;
    *) echo "未知参数：$1" >&2; exit 2 ;;
  esac
done

FFMPEG_VERSION="${FFMPEG_VERSION:-9.1}"
FF_VERSION_TAG="$(printf '%s' "$FFMPEG_VERSION" | tr -d '.')"
# FFmpeg 产物目录用的是「架构名」而不是 APK 的 ABI 名（arm64-v8a -> arm64）。
case "$ABI" in
  arm64-v8a) FF_ABI_TAG=arm64 ;;
  armeabi-v7a) FF_ABI_TAG=armv7 ;;
  *) FF_ABI_TAG="$ABI" ;;
esac

step() { echo; echo "==> $*"; }

# ── 1. NDK（FFmpeg 交叉编译要用）─────────────────────────────
pick_dir() { # pick_dir <标记文件> <候选目录...>
  local marker="$1"; shift
  local candidate
  for candidate in "$@"; do
    if [ -n "$candidate" ] && [ -d "$candidate" ] && [ -e "$candidate/$marker" ]; then
      printf '%s\n' "$candidate"; return 0
    fi
  done
  return 1
}
NDK_DIR="$(pick_dir source.properties \
            "${ANDROID_NDK_HOME:-}" "${ANDROID_NDK_ROOT:-}" "${ANDROID_NDK:-}" "${NDK:-}" \
            /d/AndroidToolchain/ndk/android-ndk-* \
            "${HOME:-/nonexistent}/Android/Sdk/ndk/"* \
            "/c/Users/${USER:-none}/AppData/Local/Android/Sdk/ndk/"*)" || true
[ -n "$NDK_DIR" ] || { echo "找不到 NDK：设置 ANDROID_NDK_HOME" >&2; exit 1; }

# ── 2. FFmpeg 静态库（下载 + 编译，或复用）────────────────────
# 环境里的 FFMPEG_DIR 常常是桌面（Windows 开发包）用的，不能直接给安卓用：
# 只有目录里真有 .a 静态库才认，否则忽略并回落默认目录。
if [ -n "${FFMPEG_DIR:-}" ] && [ ! -f "$FFMPEG_DIR/lib/libavcodec.a" ]; then
  echo "!! 忽略 FFMPEG_DIR=${FFMPEG_DIR}（没有 lib/libavcodec.a，看着像桌面开发包）" >&2
  FFMPEG_DIR=""
fi
if [ -z "${FFMPEG_DIR:-}" ]; then
  FFMPEG_DIR="$ROOT/target/ffmpeg-android-$FF_ABI_TAG-$FF_VERSION_TAG"
fi

if [ "$SKIP_FFMPEG" = 1 ]; then
  step "跳过 FFmpeg 编译（--skip-ffmpeg），使用：$FFMPEG_DIR"
  [ -f "$FFMPEG_DIR/lib/libavcodec.a" ] || {
    echo "$FFMPEG_DIR/lib/libavcodec.a 不存在；去掉 --skip-ffmpeg 让脚本现编" >&2
    exit 1
  }
else
  # Android 目前只给 arm64-v8a 编了 FFmpeg；其它 ABI 只提示，不拦（模拟器可用 --skip-ffmpeg + 自备库）
  if [ "$ABI" != "arm64-v8a" ]; then
    if [ -f "$FFMPEG_DIR/lib/libavcodec.a" ]; then
      step "FFmpeg：$ABI 复用已有库 $FFMPEG_DIR"
    else
      step "FFmpeg：$ABI 没有预编译库，跳过（APK 里将没有视频解码）"
      FFMPEG_DIR=""
    fi
  else
    EXTRA=()
    [ "$FORCE_FFMPEG" = 1 ] && EXTRA+=("--force")
    step "FFmpeg ${FFMPEG_VERSION}（下载 + 交叉编译）"
    NDK="$NDK_DIR" PREFIX="$FFMPEG_DIR" \
      bash packaging/ffmpeg/build-android.sh "${EXTRA[@]+"${EXTRA[@]}"}"
  fi
fi

# 复用已有库时也要确认 libvpx-vp9 真被编进了 libavcodec.a。旧缓存 / 只有
# libvpx.a 的目录会让 WebM 贴纸一直停在静态缩略图；在此拦截，别等装到手机才发现。
if [ -f "$FFMPEG_DIR/lib/libavcodec.a" ] && ! ffmpeg_android_has_libvpx_vp9 "$FFMPEG_DIR"; then
  echo "!! $FFMPEG_DIR 的 FFmpeg 静态库缺少 libvpx-vp9 解码器，Android WebM 贴纸会停在静态缩略图。" >&2
  echo "   请去掉 --skip-ffmpeg 重新构建（或运行 packaging/ffmpeg/build-android.sh --force）；只复制 libvpx.a 不够。" >&2
  exit 1
fi

# ── 2.5 libass 运行时（安卓 ASS 字幕直接用 libass）────────────
step "准备安卓 libass 运行时"
bash packaging/android/fetch-libass.sh "$ABI"

# ── 3. 交给打包脚本（它自己探测 SDK / JDK / Kotlin，并做 cargo ndk + aapt2 + 签名）
step "打包 APK"
ARGS=()
[ -n "${FFMPEG_DIR:-}" ] && ARGS+=("--ffmpeg-dir" "$FFMPEG_DIR")
NDK="$NDK_DIR" bash packaging/package-android.sh "${ARGS[@]+"${ARGS[@]}"}" "${PASSTHRU[@]+"${PASSTHRU[@]}"}"
