#!/usr/bin/env bash
# 用 Android NDK 交叉编译 libvpx 静态库（arm64-v8a），给 FFmpeg 的 libvpx_vp9
# 解码器使用。Telegram 视频贴纸（WebM）的透明通道在 VP9 的 BlockAdditional 里，
# FFmpeg 原生 vp9 解码器只出 I420（没有 alpha），必须启用 libvpx。
#
# 产物：$PREFIX/lib/libvpx.a 与 $PREFIX/include/vpx/*.h、lib/pkgconfig/vpx.pc。
# 一般不需要单独跑：packaging/ffmpeg/build-android.sh 会自动调用，并把产物一起
# 收进 FFMPEG_DIR/lib，Rust 侧（build.rs）显式链接 -lvpx。
#
# 用法：
#   packaging/ffmpeg/build-libvpx-android.sh
#   packaging/ffmpeg/build-libvpx-android.sh --force
#   NDK=/d/AndroidToolchain/ndk/android-ndk-r28c API=26 packaging/ffmpeg/build-libvpx-android.sh
#
# 环境变量：
#   NDK / ANDROID_NDK   NDK 根目录（与 build-android.sh 相同）
#   API                 最低 API level（默认 26）
#   LIBVPX_VERSION      libvpx 版本（默认 1.14.1）
#   LIBVPX_URL          源码 tar.gz 地址
#   LIBVPX_SHA256       源码 sha256（默认 "-"：首次下载打印实际哈希，可自行固定）
#   LIBVPX_PREFIX       安装目录（默认 target/libvpx-android-arm64）
#   JOBS                并行数
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

FORCE=0
for arg in "$@"; do
  case "$arg" in
    --force|-f) FORCE=1 ;;
    -h|--help) sed -n '2,25p' "${BASH_SOURCE[0]}"; exit 0 ;;
    *) echo "未知参数：$arg" >&2; exit 2 ;;
  esac
done

VERSION="${LIBVPX_VERSION:-1.14.1}"
URL="${LIBVPX_URL:-https://github.com/webmproject/libvpx/archive/refs/tags/v${VERSION}.tar.gz}"
SHA="${LIBVPX_SHA256:--}"
NDK="${ANDROID_NDK:-${NDK:-/d/AndroidToolchain/ndk/android-ndk-r28c}}"
API="${API:-26}"
JOBS="${JOBS:-$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)}"
PREFIX="${LIBVPX_PREFIX:-$ROOT/target/libvpx-android-arm64}"
EXTRACT_ROOT="$ROOT/target/ffsrc/libvpx-$VERSION-src"

. "$ROOT/packaging/ffmpeg/fetch.sh"

step() { echo; echo "==> $*"; }

step "libvpx ${VERSION}（arm64-v8a，API ${API}）→ $PREFIX"
if [ "$FORCE" = 0 ] && [ -f "$PREFIX/lib/libvpx.a" ] && [ -f "$PREFIX/include/vpx/vpx_decoder.h" ]; then
  echo "已有 libvpx 静态库，跳过编译：$PREFIX/lib/libvpx.a"
  exit 0
fi

[ -d "$NDK" ] || { echo "NDK 目录不存在：$NDK" >&2; exit 2; }

TOP="$(fetch_archive "$URL" "libvpx-$VERSION.tar.gz" "$SHA" "$ROOT/target/.cache/libvpx" "$EXTRACT_ROOT" | tail -n 1)"
SRC="$TOP"
[ -x "$SRC/configure" ] || { echo "解压后找不到 libvpx configure：$SRC" >&2; exit 2; }

case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*) HOST_TAG="windows-x86_64" ;;
  Darwin*)              HOST_TAG="darwin-x86_64" ;;
  *)                    HOST_TAG="linux-x86_64" ;;
esac
TOOLCHAIN="$NDK/toolchains/llvm/prebuilt/$HOST_TAG"
if [ ! -d "$TOOLCHAIN" ]; then
  TOOLCHAIN="$(ls -d "$NDK"/toolchains/llvm/prebuilt/* 2>/dev/null | head -n1)"
fi
[ -d "$TOOLCHAIN" ] || { echo "找不到 NDK toolchain：$NDK/toolchains/llvm/prebuilt/*" >&2; exit 2; }

win_path() {
  if command -v cygpath >/dev/null 2>&1; then
    cygpath -m "$1"
  else
    printf '%s' "$1"
  fi
}

with_exe() {
  if [ -x "$1.exe" ]; then printf '%s.exe' "$1"; else printf '%s' "$1"; fi
}

TRIPLE="aarch64-linux-android"
CC="$(with_exe "$TOOLCHAIN/bin/${TRIPLE}${API}-clang")"
CXX="$(with_exe "$TOOLCHAIN/bin/${TRIPLE}${API}-clang++")"
AR="$(with_exe "$TOOLCHAIN/bin/llvm-ar")"
NM="$(with_exe "$TOOLCHAIN/bin/llvm-nm")"
RANLIB="$(with_exe "$TOOLCHAIN/bin/llvm-ranlib")"
STRIP="$(with_exe "$TOOLCHAIN/bin/llvm-strip")"
for tool in "$CC" "$CXX" "$AR" "$NM" "$RANLIB" "$STRIP"; do
  [ -x "$tool" ] || { echo "缺少 NDK 工具：$tool" >&2; exit 2; }
done

SYSROOT="$TOOLCHAIN/sysroot"
cd "$SRC"
if [ -f config.mk ] || [ -f Makefile ]; then
  make distclean >/dev/null 2>&1 || true
fi

# 走通用 arm64-linux-gcc 目标 + 显式指定 NDK clang：libvpx 自带的 android 目标探测
# 依赖旧版 SDK 目录布局，NDK r28 上容易找不到工具链；编译器本身已经是
# aarch64-linux-android<API>-clang，按 Linux 目标配置产物一致且更稳。
step "configure"
# Git Bash 没有 cygpath 以外的路径转换：configure 的记录里如果用 /d/... 这种 MSYS
# 路径，原生 Windows make 会把它当成当前盘根目录，include libs.mk 时直接找不到。
# 先给实测工具传 Windows 路径，再把 configure 从 pwd 写入的源码路径改写掉。
CC="$(win_path "$CC")" CXX="$(win_path "$CXX")" AR="$(win_path "$AR")" \
NM="$(win_path "$NM")" RANLIB="$(win_path "$RANLIB")" STRIP="$(win_path "$STRIP")" \
./configure \
  --prefix="$(win_path "$PREFIX")" \
  --target=arm64-linux-gcc \
  --as=auto \
  --disable-examples \
  --disable-tools \
  --disable-docs \
  --disable-unit-tests \
  --disable-shared \
  --enable-static \
  --disable-vp8 \
  --enable-vp9 \
  --enable-pic \
  --disable-runtime-cpu-detect \
  --extra-cflags="-fPIC -O2"

if command -v cygpath >/dev/null 2>&1; then
  SRC_WIN="$(win_path "$SRC")"
  for mk in "$SRC"/libs-*.mk; do
    [ -f "$mk" ] || continue
    sed -i \
      -e "s#^SRC_PATH=\"$SRC\"#SRC_PATH=\"$SRC_WIN\"#" \
      -e "s#^SRC_PATH_BARE=$SRC#SRC_PATH_BARE=$SRC_WIN#" \
      -e "s#^ASM_CONVERSION=$SRC#ASM_CONVERSION=$SRC_WIN#" \
      "$mk"
  done
fi

step "make -j$JOBS"
make -j"$JOBS"
step "make install"
make install

[ -f "$PREFIX/lib/libvpx.a" ] || { echo "libvpx.a 没生成：$PREFIX/lib" >&2; exit 3; }
echo "==> 完成：$PREFIX/lib/libvpx.a（$(du -h "$PREFIX/lib/libvpx.a" | cut -f1)）"
