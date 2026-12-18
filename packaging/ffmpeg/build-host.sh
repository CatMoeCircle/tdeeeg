#!/usr/bin/env bash
# 宿主机（Linux / macOS）用的**精简 FFmpeg 9.1**：从固定版本的源码编成静态库，给
# ffmpeg-sys-next 用（`FFMPEG_DIR=<prefix>`）。组件白名单见 packaging/ffmpeg/minimal.sh：
# 只保留媒体播放需要的解封装 / 解码 / 解析器 / 协议，以及 ASS 字幕用的 avfilter + libass；
# 不再编全部 codec、encoder、muxer、滤镜。
#
# 为什么要自己编：ffmpeg-sys-next 9.1 要求「crate 主次版本 = FFmpeg 主次版本」，
# 而发行版仓库里的 libavcodec-dev 基本还是 5.x/6.x，装上去会直接编译失败。
#
# 用法：
#   packaging/ffmpeg/build-host.sh                  # 下载（缓存）+ 编译，约 5–15 分钟
#   packaging/ffmpeg/build-host.sh --configure-only # 只跑 configure 验证工具链
#   packaging/ffmpeg/build-host.sh --force          # 忽略已有库，强制重编
#
# 产物：target/ffmpeg-host-<版本号>/lib/libav*.a（静态；libass 本体以系统动态库链接，
# 与 Windows 的 avfilter 内置 libass 是同一套技术栈：FFmpeg avfilter 的 `ass` 滤镜）。
# 前置依赖（Linux / macOS）：
#   Linux：libass-dev、pkg-config（libass-dev 会带 FreeType / FriBidi / HarfBuzz）
#   macOS：libass、pkg-config（Homebrew：brew install libass pkg-config）
# 环境：FFMPEG_VERSION（默认 9.1）、FFMPEG_URL、FFMPEG_SHA256、PREFIX、JOBS。
#
# 注意：本文件在 Windows 上只做语法检查 / 不可用于出包（Windows 走 fetch-windows.ps1
# 的官方开发包），在 Linux / macOS 上未在本仓库的 CI 里跑过（见 docs/changes）。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

FORCE=0
CONFIGURE_ONLY=0
for arg in "$@"; do
  case "$arg" in
    --force|-f) FORCE=1 ;;
    --configure-only) CONFIGURE_ONLY=1 ;;
    -h|--help) sed -n '2,22p' "${BASH_SOURCE[0]}"; exit 0 ;;
    *) echo "未知参数：${arg}（支持 --force / --configure-only）" >&2; exit 2 ;;
  esac
done

FFMPEG_VERSION="${FFMPEG_VERSION:-9.1}"
FF_VERSION_TAG="$(printf '%s' "$FFMPEG_VERSION" | tr -d '.')"
FFMPEG_URL="${FFMPEG_URL:-https://ffmpeg.org/releases/ffmpeg-$FFMPEG_VERSION.tar.xz}"
if [ "$FFMPEG_VERSION" = "9.1" ]; then
  DEFAULT_SHA256="1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433"
else
  DEFAULT_SHA256="-"
fi
FFMPEG_SHA256="${FFMPEG_SHA256:-$DEFAULT_SHA256}"
SRC="${FFMPEG_SRC:-$ROOT/target/ffsrc/ffmpeg-$FFMPEG_VERSION}"
PREFIX="${PREFIX:-$ROOT/target/ffmpeg-host-$FF_VERSION_TAG}"
JOBS="${JOBS:-$( (getconf _NPROCESSORS_ONLN 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || echo 4) )}"

. "$ROOT/packaging/ffmpeg/fetch.sh"
. "$ROOT/packaging/ffmpeg/minimal.sh"

step() { echo; echo "==> $*"; }

case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*)
    echo "Windows 请用 packaging/ffmpeg/fetch-windows.ps1（官方开发包），本脚本只服务 Linux / macOS" >&2
    exit 2 ;;
esac

step "[1/4] 参数检查" "SRC=$SRC PREFIX=$PREFIX JOBS=$JOBS FFMPEG=$FFMPEG_VERSION"
if [ ! -x "$SRC/configure" ]; then
  step "[1.5/4] 下载 FFmpeg 源码" "$FFMPEG_URL"
  mkdir -p "$ROOT/target/ffsrc"
  fetch_archive "$FFMPEG_URL" "ffmpeg-$FFMPEG_VERSION.tar.xz" "$FFMPEG_SHA256" \
    "$ROOT/target/.cache/ffmpeg" "$ROOT/target/ffsrc" >/dev/null
  if [ -x "$ROOT/target/ffsrc/ffmpeg-$FFMPEG_VERSION/configure" ]; then
    SRC="$ROOT/target/ffsrc/ffmpeg-$FFMPEG_VERSION"
  else
    SRC="$(dirname "$(ls -1d "$ROOT/target/ffsrc"/*/configure 2>/dev/null | sort -V | tail -1)")"
  fi
  [ -x "$SRC/configure" ] || { echo "解压后找不到 configure" >&2; exit 2; }
fi

step "[2/4] 准备安装目录" "$PREFIX"
mkdir -p "$PREFIX"
if [ "$FORCE" = 0 ] && [ -f "$PREFIX/lib/$FFMPEG_MINIMAL_MARKER" ] \
   && [ -f "$PREFIX/lib/libavcodec.a" ] && [ -f "$PREFIX/lib/libavformat.a" ] \
   && [ -f "$PREFIX/lib/libavutil.a" ] && [ -f "$PREFIX/lib/libswscale.a" ] \
   && [ -f "$PREFIX/lib/libswresample.a" ] && [ -f "$PREFIX/lib/libavfilter.a" ]; then
  echo "==> 已有精简静态库（含 libavfilter.a + minimal marker），跳过编译：$PREFIX/lib（--force 可重编）"
  echo "完成：FFMPEG_DIR=$PREFIX"
  exit 0
fi

if [ -f "$SRC/config.mak" ]; then
  make -C "$SRC" distclean >/dev/null 2>&1 || true
fi

# ASS 字幕（avfilter 的 ass 滤镜）需要系统 libass 开发文件；缺了直接给安装提示，
# 不等到 FFmpeg configure 深处才失败。理论接入：未在 Linux / macOS 实际验证。
if ! command -v pkg-config >/dev/null 2>&1; then
  echo "!! 缺少 pkg-config：ASS 字幕需要 pkg-config 定位系统 libass（avfilter 的 ass 滤镜）" >&2
  echo "   Linux：sudo apt-get install libass-dev pkg-config；macOS：brew install libass pkg-config" >&2
  exit 2
fi
if ! pkg-config --exists 'libass >= 0.11.0'; then
  echo "!! 未找到系统 libass（pkg-config libass 失败）" >&2
  echo "   Linux：sudo apt-get install libass-dev；macOS：brew install libass" >&2
  exit 2
fi
echo "==> 系统 libass：$(pkg-config --modversion libass)（$(pkg-config --variable=libdir libass)）"

step "[3/4] configure" "精简组件白名单，静态库，不编 ffmpeg/ffprobe；开启 avfilter + libass（ASS ass 滤镜）"
cd "$SRC"
./configure \
  --prefix="$PREFIX" \
  --disable-everything \
  --disable-doc \
  --disable-debug \
  --disable-programs \
  --disable-avdevice \
  --enable-avcodec \
  --enable-avformat \
  --enable-avutil \
  --enable-avfilter \
  --enable-swscale \
  --enable-swresample \
  --enable-network \
  --enable-protocol="$FFMPEG_MINIMAL_PROTOCOLS" \
  --enable-demuxer="$FFMPEG_MINIMAL_DEMUXERS" \
  --enable-decoder="$FFMPEG_MINIMAL_VIDEO_DECODERS,$FFMPEG_MINIMAL_AUDIO_DECODERS,$FFMPEG_MINIMAL_SUBTITLE_DECODERS" \
  --enable-parser="$FFMPEG_MINIMAL_PARSERS" \
  --enable-filter="$FFMPEG_MINIMAL_FILTERS" \
  --enable-libass \
  --disable-autodetect \
  --disable-zlib \
  --disable-bzlib \
  --disable-lzma \
  --disable-iconv \
  --disable-gpl \
  --disable-version3 \
  --disable-nonfree \
  --enable-static \
  --disable-shared \
  --extra-cflags="-O2" \
  ${FFMPEG_EXTRA_ARGS:-}

if [ "$CONFIGURE_ONLY" = 1 ]; then
  step "[3/4] configure 完成" "--configure-only：不编译"
  [ -f "$SRC/ffbuild/config.mak" ] || { echo "configure 没有生成 ffbuild/config.mak" >&2; exit 3; }
  echo "configure 通过：FFMPEG_DIR=$PREFIX"
  exit 0
fi

step "[4/4] make -j$JOBS" "编译中（约 5–15 分钟）"
make -j"$JOBS"
make install
: > "$PREFIX/lib/$FFMPEG_MINIMAL_MARKER"

LIBS="$(find "$PREFIX/lib" -maxdepth 1 -name 'lib*.a' | wc -l | tr -d ' ')"
[ "$LIBS" -ge 6 ] || { echo "$PREFIX/lib 下只有 $LIBS 个静态库，编译可能没成功" >&2; exit 3; }
[ -f "$PREFIX/lib/libavfilter.a" ] || { echo "$PREFIX/lib/libavfilter.a 不存在：avfilter 未编出，ASS 字幕的 libass 滤镜不可用" >&2; exit 3; }
[ -f "$PREFIX/lib/$FFMPEG_MINIMAL_MARKER" ] || { echo "$PREFIX/lib/$FFMPEG_MINIMAL_MARKER 不存在" >&2; exit 3; }
ls -lh "$PREFIX"/lib/libav*.a
echo "完成：FFMPEG_DIR=$PREFIX"
