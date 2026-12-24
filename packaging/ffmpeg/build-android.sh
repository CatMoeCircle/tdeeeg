#!/usr/bin/env bash
# 用 Android NDK 交叉编译 FFmpeg 静态库（默认 arm64-v8a），给 Rust 侧的 ffmpeg-sys-next
# 链接。只产出库文件（libavcodec / libavformat / libavfilter / libswscale / libswresample /
# libavutil），不编 avdevice / postproc，也不编 ffmpeg/ffprobe 可执行文件。
#
# 硬解：--enable-mediacodec + --enable-jni，Rust 侧用 h264_mediacodec / hevc_mediacodec
# 等 decoder 走 MediaCodec（Surface 零拷贝需要 av_jni_set_java_vm 传 JavaVM）。
# 网络保持开启（流式播放要 http/https/tcp 等协议），不要加 --disable-network。
#
# 许可：--disable-gpl --disable-version3，产物是 LGPL，可随 APK 分发。
#
# 源码默认自动下载（ffmpeg.org 的正式 tar.xz，带 sha256 校验）到 target/ffsrc；
# 已经有同版本源码 / 已经编译过就直接复用，不重复跑 configure/make。
#
# 用法：
#   packaging/ffmpeg/build-android.sh                 # 首次：下载 + 编译（约 5–15 分钟）
#   packaging/ffmpeg/build-android.sh --force         # 忽略已有产物，强制重新编译
#   packaging/ffmpeg/build-android.sh --configure-only # 只跑 configure（验证工具链，约 1 分钟）
#   FFMPEG_SRC=/path/to/ffmpeg-9.1 packaging/ffmpeg/build-android.sh
#   NDK=/d/AndroidToolchain/ndk/android-ndk-r28c API=26 packaging/ffmpeg/build-android.sh
#
# 产物：$PREFIX/lib/libav*.a（默认 target/ffmpeg-android-arm64-91/lib，随 FFMPEG_VERSION 走）。
# Rust 侧链接：build.rs / .cargo/config 里加
#   cargo:rustc-link-search=native=<PREFIX>/lib
#   cargo:rustc-link-lib=static=avcodec（avformat/avfilter/swscale/swresample/avutil 同理）
# 再按需 -lz -lm -llog（mediacodec 走 NDK 的 libandroid / liblog）。
#
# 环境变量：
#   NDK / ANDROID_NDK  NDK 根目录（默认 /d/AndroidToolchain/ndk/android-ndk-r28c）
#   API                最低 API level（默认 26；clang 目标三元组会带上它）
#   FFMPEG_VERSION     要下载的版本（默认 9.1，必须与 ffmpeg-sys-next 主次版本一致）
#   FFMPEG_URL         源码下载地址（默认 ffmpeg.org 的 release tar.xz）
#   FFMPEG_SHA256      源码 sha256（默认按 FFMPEG_VERSION 固定；改成 "-" 可跳过校验）
#   FFMPEG_SRC         FFmpeg 源码目录（默认 target/ffsrc/ffmpeg-<版本>，不存在就下载）
#   PREFIX             安装目录（默认 target/ffmpeg-android-arm64-<版本号>）
#   JOBS               并行数（默认 CPU 核数）
#   FFMPEG_EXTRA_ARGS  追加给 configure 的参数（空格分隔写成一整串）
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

FORCE=0
# 只跑 configure 不编译：用来快速验证工具链 / 路径（CI 与排障都省十几分钟）。
CONFIGURE_ONLY=0
for arg in "$@"; do
  case "$arg" in
    --force|-f) FORCE=1 ;;
    --configure-only) CONFIGURE_ONLY=1 ;;
    -h|--help) sed -n '2,40p' "${BASH_SOURCE[0]}"; exit 0 ;;
    *) echo "未知参数：${arg}（支持 --force / --configure-only）" >&2; exit 2 ;;
  esac
done

FFMPEG_VERSION="${FFMPEG_VERSION:-9.1}"
# 版本号去掉点，用来区分不同版本的产物目录（9.1 -> 91）。
FF_VERSION_TAG="$(printf '%s' "$FFMPEG_VERSION" | tr -d '.')"

NDK="${ANDROID_NDK:-${NDK:-/d/AndroidToolchain/ndk/android-ndk-r28c}}"
API="${API:-26}"
FFMPEG_URL="${FFMPEG_URL:-https://ffmpeg.org/releases/ffmpeg-$FFMPEG_VERSION.tar.xz}"
# 9.1 的官方 tar.xz（本机实测哈希；换版本时同步改这里，或显式传 FFMPEG_SHA256=- 跳过校验）。
if [ "$FFMPEG_VERSION" = "9.1" ]; then
  DEFAULT_SHA256="1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433"
else
  DEFAULT_SHA256="-"
fi
FFMPEG_SHA256="${FFMPEG_SHA256:-$DEFAULT_SHA256}"
SRC="${FFMPEG_SRC:-$ROOT/target/ffsrc/ffmpeg-$FFMPEG_VERSION}"
PREFIX="${PREFIX:-$ROOT/target/ffmpeg-android-arm64-$FF_VERSION_TAG}"
# libvpx（VP9 透明贴纸解码）：单独编译后随 FFmpeg 静态库一起收进 $PREFIX/lib。
LIBVPX_VERSION="${LIBVPX_VERSION:-1.14.1}"
VPX_PREFIX="${LIBVPX_PREFIX:-$ROOT/target/libvpx-android-arm64}"
JOBS="${JOBS:-$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)}"

# 下载器（fetch_archive / fetch_file）：FFmpeg 源码缺失时用。
. "$ROOT/packaging/ffmpeg/fetch.sh"
. "$ROOT/packaging/ffmpeg/minimal.sh"
. "$ROOT/packaging/ffmpeg/android-libvpx.sh"

# 目标固定 arm64-v8a：改 ABI 就把这三行一起换（并同步 PREFIX 默认值）。
ABI="arm64-v8a"
FF_ARCH="aarch64"
TRIPLE="aarch64-linux-android"

CURRENT_STEP="参数检查"
trap 'code=$?; [ $code -eq 0 ] || echo "!! 失败于步骤 [$CURRENT_STEP]（退出码 ${code}），看它上面最后一段 configure / make 输出" >&2' ERR
step() { CURRENT_STEP="$1"; echo; echo "==> [$1] $2"; }

step "1/6 参数检查" "NDK=$NDK API=$API SRC=$SRC PREFIX=$PREFIX JOBS=$JOBS FFMPEG=$FFMPEG_VERSION"

[ -d "$NDK" ] || { echo "NDK 目录不存在：${NDK}（用 NDK=... 指定，MSYS 路径如 /d/AndroidToolchain/ndk/android-ndk-r28c）" >&2; exit 2; }

# 源码缺失就自动下载：ffmpeg-<版本>.tar.xz → target/ffsrc/ffmpeg-<版本>（带 sha256 校验）。
if [ ! -x "$SRC/configure" ]; then
  step "1.5/6 下载 FFmpeg 源码" "$FFMPEG_URL"
  FFSRC_ROOT="$ROOT/target/ffsrc"
  mkdir -p "$FFSRC_ROOT"
  fetch_archive "$FFMPEG_URL" "ffmpeg-$FFMPEG_VERSION.tar.xz" "$FFMPEG_SHA256" \
    "$ROOT/target/.cache/ffmpeg" "$FFSRC_ROOT" >/dev/null
  if [ -x "$FFSRC_ROOT/ffmpeg-$FFMPEG_VERSION/configure" ]; then
    SRC="$FFSRC_ROOT/ffmpeg-$FFMPEG_VERSION"
  else
    # 压缩包里顶层目录名带小版本号（ffmpeg-9.1.1）之类：退回到最新的那个 configure。
    SRC="$(dirname "$(ls -1d "$FFSRC_ROOT"/*/configure 2>/dev/null | sort -V | tail -1)")"
  fi
  [ -x "$SRC/configure" ] || { echo "解压后仍然找不到 configure（${FFSRC_ROOT}）" >&2; exit 2; }
fi

# NDK 的 prebuilt 目录名随宿主平台变化（windows-x86_64 / linux-x86_64 / darwin-x86_64）。
case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*) HOST_TAG="windows-x86_64" ;;
  Darwin*)              HOST_TAG="darwin-x86_64" ;;
  *)                    HOST_TAG="linux-x86_64" ;;
esac
TOOLCHAIN="$NDK/toolchains/llvm/prebuilt/$HOST_TAG"
if [ ! -d "$TOOLCHAIN" ]; then
  # 宿主标签猜错时退回实际存在的那个（NDK 每个包只有一个 prebuilt 目录）。
  TOOLCHAIN="$(ls -d "$NDK"/toolchains/llvm/prebuilt/* 2>/dev/null | head -n1)"
fi
[ -d "$TOOLCHAIN" ] || { echo "找不到 NDK toolchain：$NDK/toolchains/llvm/prebuilt/*" >&2; exit 2; }

# clang / ar / ranlib 都是**原生 Windows 程序**，不认 MSYS 的 /d/... 路径，
# 传给它们之前必须转成 D:/... 形式（cygpath -m），否则 configure 的
# 「C compiler test」会报 unable to create an executable file。
win_path() {
  if command -v cygpath >/dev/null 2>&1; then
    cygpath -m "$1"
  else
    printf '%s' "$1"
  fi
}

SYSROOT="$TOOLCHAIN/sysroot"

# Windows 下 NDK 的工具都带 .exe：configure 拿到不带后缀的路径时 exec 会失败
# （报 aarch64-linux-android26-clang is unable to create an executable file）。
with_exe() {
  if [ -x "$1.exe" ]; then
    printf '%s.exe' "$1"
  else
    printf '%s' "$1"
  fi
}

CC="$(with_exe "$TOOLCHAIN/bin/${TRIPLE}${API}-clang")"
CXX="$(with_exe "$TOOLCHAIN/bin/${TRIPLE}${API}-clang++")"
AR="$(with_exe "$TOOLCHAIN/bin/llvm-ar")"
RANLIB="$(with_exe "$TOOLCHAIN/bin/llvm-ranlib")"
STRIP="$(with_exe "$TOOLCHAIN/bin/llvm-strip")"
NM="$(with_exe "$TOOLCHAIN/bin/llvm-nm")"

for tool in "$CC" "$CXX" "$AR" "$RANLIB" "$STRIP" "$NM"; do
  [ -x "$tool" ] || { echo "缺少 NDK 工具：${tool}（API=$API 太老或 NDK 不完整？）" >&2; exit 2; }
done

step "2/6 准备安装目录" "$PREFIX"
mkdir -p "$PREFIX"

# 视频贴纸（WebM）的 alpha 只有 libvpx 的 VP9 解码器能解出来，FFmpeg 原生 vp9
# 只出 I420。先把 libvpx 编成 arm64 静态库；脚本本身在产物齐全时会跳过。
VPX_FORCE_ARGS=()
if [ "$FORCE" = 1 ]; then
  VPX_FORCE_ARGS+=(--force)
fi
LIBVPX_PREFIX="$VPX_PREFIX" NDK="$NDK" API="$API" LIBVPX_VERSION="$LIBVPX_VERSION" \
  bash "$ROOT/packaging/ffmpeg/build-libvpx-android.sh" ${VPX_FORCE_ARGS[@]+"${VPX_FORCE_ARGS[@]}"}

# 已经编译过同一版本（6 个静态库 + libvpx 齐全，且 FFmpeg 配置里启用了 libvpx）
# 就跳过 make：整条链路可反复跑，只有源码 / 版本 / PREFIX / 依赖变了才会重新编译
# （--force 可强制）。
if [ "$FORCE" = 0 ] && [ -f "$PREFIX/lib/$FFMPEG_MINIMAL_MARKER" ] \
   && [ -f "$PREFIX/lib/libavcodec.a" ] && [ -f "$PREFIX/lib/libavformat.a" ] \
   && [ -f "$PREFIX/lib/libavfilter.a" ] && [ -f "$PREFIX/lib/libavutil.a" ] \
   && [ -f "$PREFIX/lib/libswscale.a" ] \
   && [ -f "$PREFIX/lib/libswresample.a" ] && [ -f "$PREFIX/lib/libvpx.a" ] \
   && grep -qE '^CONFIG_LIBVPX(_VP9_DECODER)?=yes' "$SRC/ffbuild/config.mak" 2>/dev/null \
   && ffmpeg_android_has_libvpx_vp9 "$PREFIX"; then
  echo "==> 已有精简 FFmpeg 静态库（minimal marker），跳过编译：$PREFIX/lib"
  echo "    （要重新编译：packaging/ffmpeg/build-android.sh --force）"
  ls -lh "$PREFIX/lib"/*.a
  echo "完成：FFMPEG_DIR=$PREFIX"
  exit 0
fi

# configure 在源码目录里生成 config.h / config.mak；换 ABI 重编前先 make distclean。
if [ -f "$SRC/ffbuild/config.mak" ]; then
  echo "检测到已有构建配置，先 make distclean 避免沿用上一次的 ABI / 工具链"
  make -C "$SRC" distclean >/dev/null 2>&1 || true
fi

# av1_mediacodec 是 FFmpeg 7.0 才有的 decoder；旧源码树下自动去掉，免得 configure 报未知 decoder。
# configure 里它写作 `av1_mediacodec_decoder_deps=...`，所以按前缀匹配（不能要求后面是空格/逗号）。
MC_DECODERS="h264_mediacodec,hevc_mediacodec,mpeg4_mediacodec,vp8_mediacodec,vp9_mediacodec"
if grep -qE '^av1_mediacodec_decoder' "$SRC/configure"; then
  MC_DECODERS="$MC_DECODERS,av1_mediacodec"
else
  echo "源码里的 configure 没有 av1_mediacodec（FFmpeg < 7.0），跳过该 decoder"
fi

# decoder / parser 显式点名（不依赖 FFmpeg 默认开关漂移）；网络协议不裁剪（流式播放）。
EXTRA_ARGS=()
if [ -n "${FFMPEG_EXTRA_ARGS:-}" ]; then
  # shellcheck disable=SC2206  # 允许用空格分隔追加多个 configure 参数
  EXTRA_ARGS=(${FFMPEG_EXTRA_ARGS})
fi
# libvpx-vp9：视频贴纸的透明通道必需（见 build-libvpx-android.sh）。
EXTRA_ARGS+=(--enable-libvpx --enable-decoder=libvpx_vp9)
PKG_CONFIG_BIN="$(command -v pkg-config 2>/dev/null || command -v pkgconf 2>/dev/null || true)"
if [ -z "$PKG_CONFIG_BIN" ]; then
  echo "!! 找不到 pkg-config / pkgconf：FFmpeg configure 要靠它定位 libvpx（MSYS2 可装 pkgconf）" >&2
  exit 2
fi
PKG_CONFIG_BIN="$(with_exe "$PKG_CONFIG_BIN")"
export PKG_CONFIG_PATH="$(win_path "$VPX_PREFIX/lib/pkgconfig")${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"


# FFmpeg 的 configure 需要一个能跑在本机的宿主 C 编译器来验证 C11 支持
# （报错 Host compiler lacks C11 support / gcc: command not found 就是缺它）。
# 必须在 configure 之前把它放进 PATH，否则 configure 内部的 gcc 探测会失败。
if ! command -v gcc >/dev/null 2>&1; then
  for dir in /c/Users/*/AppData/Local/Microsoft/WinGet/Packages/*WinLibs*/mingw64/bin \
             /c/msys64/mingw64/bin /mingw64/bin; do
    if [ -x "$dir/gcc.exe" ]; then
      export PATH="$dir:$PATH"
      echo "宿主 gcc 不在 PATH，已追加：$dir"
      break
    fi
  done
fi
if ! command -v gcc >/dev/null 2>&1; then
  echo "!! 找不到宿主 C 编译器 gcc，configure 会失败。装：winget install BrechtSanders.WinLibs.POSIX.UCRT" >&2
fi

step "3/6 configure" "目标 ${ABI}（${TRIPLE}，API ${API}）"
# 必须在源码目录里 configure + make：FFmpeg 的 configure 把 Makefile 写到当前目录，
# 而 make 又在当前目录找它。
cd "$SRC"
./configure \
  --prefix="$(win_path "$PREFIX")" \
  --disable-everything \
  --enable-cross-compile \
  --target-os=android \
  --arch="$FF_ARCH" \
  --cpu=armv8-a \
  --cc="$(win_path "$CC")" \
  --cxx="$(win_path "$CXX")" \
  --ar="$(win_path "$AR")" \
  --ranlib="$(win_path "$RANLIB")" \
  --strip="$(win_path "$STRIP")" \
  --nm="$(win_path "$NM")" \
  --sysroot="$(win_path "$SYSROOT")" \
  --enable-pic \
  --disable-symver \
  --disable-autodetect \
  --enable-static \
  --disable-shared \
  --disable-programs \
  --disable-doc \
  --disable-debug \
  --disable-avdevice \
  --enable-avcodec \
  --enable-avformat \
  --enable-avfilter \
  --enable-avutil \
  --enable-swscale \
  --enable-swresample \
  --enable-network \
  --enable-protocol="$FFMPEG_MINIMAL_PROTOCOLS" \
  --enable-demuxer="$FFMPEG_MINIMAL_DEMUXERS" \
  --enable-jni \
  --enable-mediacodec \
  --disable-gpl \
  --disable-version3 \
  --disable-nonfree \
  --enable-decoder="$FFMPEG_MINIMAL_VIDEO_DECODERS,$FFMPEG_MINIMAL_AUDIO_DECODERS,$FFMPEG_MINIMAL_SUBTITLE_DECODERS,$MC_DECODERS" \
  --enable-parser="$FFMPEG_MINIMAL_PARSERS" \
  --enable-filter="$FFMPEG_MINIMAL_FILTERS" \
  --extra-cflags="--sysroot=$(win_path "$SYSROOT") -fPIC -D__ANDROID_API__=$API -O2 -I$(win_path "$VPX_PREFIX/include")" \
  --extra-ldflags="--sysroot=$(win_path "$SYSROOT") -fPIC -L$(win_path "$VPX_PREFIX/lib")" \
  --pkg-config="$(win_path "$PKG_CONFIG_BIN")" \
  ${EXTRA_ARGS[@]+"${EXTRA_ARGS[@]}"}

if [ "$CONFIGURE_ONLY" = 1 ]; then
  step "3/6 configure 完成" "--configure-only：不编译，退出"
  [ -f "$SRC/ffbuild/config.mak" ] || { echo "configure 没有生成 ffbuild/config.mak" >&2; exit 3; }
  grep -E '^(CC|target_os|ARCH)=' "$SRC/ffbuild/config.mak" | head -5
  echo "configure 通过：工具链与路径都没问题"
  exit 0
fi

# avformat 的依赖顺序不用管，静态库链接顺序由调用方 / pkg-config 处理。
step "4/6 make -j$JOBS" "编译中（arm64 全量约 5–15 分钟）"
make -j"$JOBS"
step "5/6 安装库与头文件" "复制到 $PREFIX"
# Windows 的 make install 会把几十个头文件拼成一条超长命令行，触发
# sh 的 32K 限制后报 unexpected EOF；这里按库目录复制同样内容。
mkdir -p "$PREFIX/lib" "$PREFIX/include"
for lib in avcodec avformat avfilter avutil swscale swresample; do
  cp "$SRC/lib$lib/lib$lib.a" "$PREFIX/lib/"
  mkdir -p "$PREFIX/include/lib$lib"
  cp "$SRC/lib$lib"/*.h "$PREFIX/include/lib$lib/"
done

# 把依赖的 libvpx 静态库 / 头文件一起收进 FFmpeg 前缀：Rust 侧只认 FFMPEG_DIR，
# build.rs 在 Android 目标上显式链接 -lvpx（见 build.rs 的 cargo:rustc-link-lib）。
mkdir -p "$PREFIX/lib" "$PREFIX/include/vpx"
cp -f "$VPX_PREFIX/lib/libvpx.a" "$PREFIX/lib/libvpx.a"
cp -a "$VPX_PREFIX/include/vpx/." "$PREFIX/include/vpx/"
if ! ffmpeg_android_has_libvpx_vp9 "$PREFIX"; then
  echo "!! FFmpeg 静态库里没有 libvpx-vp9 解码器（缺 ff_libvpx_vp9_decoder）；请检查 configure 的 libvpx 配置" >&2
  exit 3
fi
: > "$PREFIX/lib/$FFMPEG_MINIMAL_MARKER"

step "6/6 校验产物" "$PREFIX/lib/*.a"
LIBS=()
while IFS= read -r lib; do
  LIBS+=("$lib")
done < <(find "$PREFIX/lib" -maxdepth 1 -name '*.a' | sort)
[ "${#LIBS[@]}" -gt 0 ] || { echo "$PREFIX/lib 下没有 .a，configure/make 可能没真正跑成功" >&2; exit 3; }

echo "--- 静态库列表（共 ${#LIBS[@]} 个）---"
ls -lh "${LIBS[@]}"
echo "--- 架构确认（应为 AArch64 / aarch64）---"
"$TOOLCHAIN/bin/llvm-readelf" -h "$PREFIX/lib/libavcodec.a" 2>/dev/null | grep -m1 'Machine' || echo "（llvm-readelf 不可用，跳过架构检查）"
TOTAL="$(du -ch "${LIBS[@]}" | tail -n1 | cut -f1)"
echo "--- 总大小：$TOTAL ---"
echo "完成：把这个目录接到 ffmpeg-sys-next（FFMPEG_DIR=$PREFIX 或 rustc-link-search）"
