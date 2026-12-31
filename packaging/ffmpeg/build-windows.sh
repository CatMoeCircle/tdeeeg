#!/usr/bin/env bash
# Build the trimmed FFmpeg 9.1 shared DLLs for Windows x64 with MSYS2 MinGW-w64.
#
# Run this inside an MSYS2 UCRT64 shell (GitHub Actions: msys2/setup-msys2@v2),
# not in Windows PowerShell. The shared DLLs are the six runtime libraries the app
# imports; MinGW also generates MSVC-compatible import libraries.
#
# Required MSYS2 packages:
#   pacman -S --needed make nasm diffutils tar xz \
#     mingw-w64-ucrt-x86_64-gcc mingw-w64-ucrt-x86_64-pkgconf \
#     mingw-w64-ucrt-x86_64-libass mingw-w64-ucrt-x86_64-dav1d \
#     mingw-w64-ucrt-x86_64-libvpx
#
# Output (kept in target/, never committed):
#   target/ffmpeg-win/ffmpeg-minimal-win64-shared/bin   avcodec-*.dll ... + versioned .lib
#   target/ffmpeg-win/ffmpeg-minimal-win64-shared/lib   include/ + unversioned <name>.lib
#   target/ffmpeg-win/ffmpeg-minimal-win64-shared/include
#
# Usage:
#   packaging/ffmpeg/build-windows.sh [--force] [--configure-only]
# Environment: FFMPEG_VERSION (9.1), FFMPEG_URL, FFMPEG_SHA256, FFMPEG_SRC, PREFIX, JOBS.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

FORCE=0
CONFIGURE_ONLY=0
for arg in "$@"; do
  case "$arg" in
    --force|-f) FORCE=1 ;;
    --configure-only) CONFIGURE_ONLY=1 ;;
    -h|--help) sed -n '2,26p' "${BASH_SOURCE[0]}"; exit 0 ;;
    *) echo "未知参数：${arg}（支持 --force / --configure-only）" >&2; exit 2 ;;
  esac
done

case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*) ;;
  *) echo "build-windows.sh 必须在 MSYS2 MinGW64 里运行" >&2; exit 2 ;;
esac

FFMPEG_VERSION="${FFMPEG_VERSION:-9.1}"
FFMPEG_URL="${FFMPEG_URL:-https://ffmpeg.org/releases/ffmpeg-$FFMPEG_VERSION.tar.xz}"
if [ "$FFMPEG_VERSION" = "9.1" ]; then
  DEFAULT_SHA256="1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433"
else
  DEFAULT_SHA256="-"
fi
FFMPEG_SHA256="${FFMPEG_SHA256:-$DEFAULT_SHA256}"
SRC="${FFMPEG_SRC:-$ROOT/target/ffsrc/ffmpeg-$FFMPEG_VERSION}"
PREFIX="${PREFIX:-$ROOT/target/ffmpeg-win/ffmpeg-minimal-win64-shared}"
JOBS="${JOBS:-$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)}"

. "$ROOT/packaging/ffmpeg/fetch.sh"
. "$ROOT/packaging/ffmpeg/minimal.sh"

step() { echo; echo "==> $*"; }
step "[1/4] 参数检查" "SRC=$SRC PREFIX=$PREFIX JOBS=$JOBS FFMPEG=$FFMPEG_VERSION"

for tool in gcc g++ make nasm pkg-config dlltool objdump; do
  command -v "$tool" >/dev/null 2>&1 || { echo "缺少 MSYS2 工具：$tool" >&2; exit 2; }
done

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
if [ "$FORCE" = 0 ] && [ -f "$PREFIX/lib/$FFMPEG_MINIMAL_MARKER" ]; then
  dll_ok=1
  for name in avcodec avformat avfilter avutil swresample swscale; do
    [ "$(find "$PREFIX/bin" -maxdepth 1 -name "$name-*.dll" 2>/dev/null | wc -l | tr -d ' ')" = "1" ] || dll_ok=0
    [ -f "$PREFIX/lib/$name.lib" ] || dll_ok=0
  done
  if [ "$dll_ok" = 1 ]; then
    echo "==> 已有精简 Windows FFmpeg（DLL + 导入库 + marker），跳过编译：$PREFIX"
    echo "完成：FFMPEG_DIR=$PREFIX"
    exit 0
  fi
fi

for pkg in libass dav1d vpx; do
  if ! pkg-config --exists "$pkg"; then
    echo "!! 未找到 pkg-config 包 ${pkg}（MSYS2 UCRT64 装 mingw-w64-ucrt-x86_64-libass / -dav1d / -libvpx）" >&2
    exit 2
  fi
  echo "==> pkg-config ${pkg}：$(pkg-config --modversion "$pkg")"
done

if [ -f "$SRC/ffbuild/config.mak" ]; then
  make -C "$SRC" distclean >/dev/null 2>&1 || true
fi

step "[3/4] configure" "精简组件白名单，Win64 shared DLL，libass / libdav1d / libvpx 静态并入"
cd "$SRC"
./configure \
  --prefix="$PREFIX" \
  --target-os=mingw32 \
  --arch=x86_64 \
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
  --enable-decoder="$FFMPEG_MINIMAL_VIDEO_DECODERS,$FFMPEG_MINIMAL_AUDIO_DECODERS,$FFMPEG_MINIMAL_SUBTITLE_DECODERS,libdav1d,libvpx_vp9" \
  --enable-parser="$FFMPEG_MINIMAL_PARSERS" \
  --enable-filter="$FFMPEG_MINIMAL_FILTERS" \
  --enable-libass \
  --enable-libdav1d \
  --enable-libvpx \
  --enable-schannel \
  --enable-hwaccel=h264_d3d11va,h264_d3d11va2,h264_dxva2,hevc_d3d11va,hevc_d3d11va2,hevc_dxva2,av1_d3d11va,av1_d3d11va2,av1_dxva2,vp9_d3d11va,vp9_d3d11va2,vp9_dxva2,vc1_d3d11va,vc1_d3d11va2,vc1_dxva2,mpeg2_d3d11va,mpeg2_d3d11va2,mpeg2_dxva2 \
  --disable-autodetect \
  --disable-zlib \
  --disable-bzlib \
  --disable-lzma \
  --disable-iconv \
  --disable-gpl \
  --disable-version3 \
  --disable-nonfree \
  --enable-shared \
  --disable-static \
  --enable-w32threads \
  --pkg-config-flags="--static" \
  --extra-cflags="-O2" \
  --extra-ldflags="-static -s" \
  --extra-libs="-lstdc++" \
  ${FFMPEG_EXTRA_ARGS:-}

if [ "$CONFIGURE_ONLY" = 1 ]; then
  step "[3/4] configure 完成" "--configure-only：不编译"
  [ -f "$SRC/ffbuild/config.mak" ] || { echo "configure 没有生成 ffbuild/config.mak" >&2; exit 3; }
  echo "configure 通过：FFMPEG_DIR=$PREFIX"
  exit 0
fi

step "[4/4] make -j$JOBS" "编译中"
make -j"$JOBS"
make install

# FFmpeg's MinGW install puts the versioned import libraries (avcodec-63.lib) next to
# the DLLs in bin/ and the GNU import libs (libavcodec.dll.a) in lib/. Rust/ffmpeg-sys-next
# on windows-msvc asks the linker for bare avcodec.lib; provide that name in lib/.
for name in avcodec avformat avfilter avutil swresample swscale; do
  src_lib="$PREFIX/bin/$name.lib"
  if [ ! -f "$src_lib" ]; then
    versioned=("$PREFIX/bin/$name"-*.lib)
    if [ "${#versioned[@]}" -eq 1 ] && [ -f "${versioned[0]}" ]; then
      src_lib="${versioned[0]}"
    fi
  fi
  [ -f "$src_lib" ] || { echo "找不到 $name.lib（ffmpeg install 的导入库）" >&2; exit 3; }
  cp -f "$src_lib" "$PREFIX/lib/$name.lib"
done

# The DLLs must not depend on separate libass/dav1d/vpx/freetype/... DLLs: only the six
# FFmpeg DLLs are shipped next to tdeeeg.exe. -static + pkg-config --static pull those
# libraries into the DLLs; fail loudly if anything slipped through.
if command -v objdump >/dev/null 2>&1; then
  bad=""
  for dll in "$PREFIX"/bin/avcodec-*.dll "$PREFIX"/bin/avformat-*.dll "$PREFIX"/bin/avfilter-*.dll "$PREFIX"/bin/avutil-*.dll "$PREFIX"/bin/swresample-*.dll "$PREFIX"/bin/swscale-*.dll; do
    [ -f "$dll" ] || continue
    extra="$(objdump -p "$dll" | awk '/DLL Name:/{print $3}' | grep -Eiv '^(avcodec|avformat|avfilter|avutil|swresample|swscale)-[0-9]+\.dll$' | grep -Ei '^(libass|ass|freetype|harfbuzz|fribidi|fontconfig|dav1d|libdav1d|vpx|libvpx|libwinpthread|libgcc|libstdc\+\+|glib|gobject|pango|cairo|unibreak|zlib|z)' || true)"
    if [ -n "$extra" ]; then
      bad="$bad\n$(basename "$dll"): $extra"
    fi
  done
  if [ -n "$bad" ]; then
    echo "!! FFmpeg DLL 仍依赖非系统 DLL，不能只发 6 个 DLL：" >&2
    printf '%b\n' "$bad" >&2
    exit 3
  fi
fi

: > "$PREFIX/lib/$FFMPEG_MINIMAL_MARKER"
for name in avcodec avformat avfilter avutil swresample swscale; do
  [ "$(find "$PREFIX/bin" -maxdepth 1 -name "$name-*.dll" | wc -l | tr -d ' ')" = "1" ] || {
    echo "缺少 $name-*.dll" >&2
    exit 3
  }
  [ -f "$PREFIX/lib/$name.lib" ] || { echo "缺少 $PREFIX/lib/$name.lib" >&2; exit 3; }
done
ls -lh "$PREFIX/bin"/*.dll "$PREFIX/lib"/*.lib | sed -n '1,30p'
echo "完成：FFMPEG_DIR=$PREFIX"
