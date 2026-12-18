#!/usr/bin/env bash
# 下载并提取安卓 libass 运行时（libass.so）。
#
# 来源：Maven Central 的 io.github.peerless2012:ass:0.5.1（libass-android 项目的预构建包）。
# 它是 libass 0.17.3 + FreeType / FriBidi / HarfBuzz / Fontconfig / Expat / libunibreak 的
# 自包含共享库（NEEDED 只有系统 libz/libm/libdl/libc），16KB LOAD 对齐，arm64-v8a /
# armeabi-v7a / x86_64 / x86 四个 ABI 都有。AAR 固定版本与 sha256，缓存到
# target/.cache/libass/，只把目标 ABI 的 libass.so 铺到 packaging/bin/android-<abi>/。
#
# 用法：
#   bash packaging/android/fetch-libass.sh [arm64-v8a|armeabi-v7a|x86_64|x86]
# 产物：packaging/bin/android-<abi>/libass.so（被 .gitignore 忽略，打包脚本会带进 APK）。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
ABI="${1:-arm64-v8a}"
case "$ABI" in
  arm64-v8a|armeabi-v7a|x86_64|x86) ;;
  *) echo "不支持的 ABI：$ABI" >&2; exit 2 ;;
esac

LIBASS_AAR_VERSION="0.5.1"
LIBASS_AAR_URL="https://repo1.maven.org/maven2/io/github/peerless2012/ass/${LIBASS_AAR_VERSION}/ass-${LIBASS_AAR_VERSION}.aar"
# 2026-12-16 实际下载的 ass-0.5.1.aar（29 MB）sha256。
LIBASS_AAR_SHA256="c0734f2aa49ffeb29b5b2dbea0bcab00e6aa185a51100623861a5481a75692b2"
CACHE_DIR="$ROOT/target/.cache/libass"
ARCHIVE="$CACHE_DIR/ass-${LIBASS_AAR_VERSION}.aar"
DEST_DIR="$ROOT/packaging/bin/android-$ABI"
DEST="$DEST_DIR/libass.so"

. "$ROOT/packaging/ffmpeg/fetch.sh"
fetch_file "$LIBASS_AAR_URL" "$ARCHIVE" "$LIBASS_AAR_SHA256"

TMP="$DEST.tmp"
if command -v unzip >/dev/null 2>&1; then
  unzip -p "$ARCHIVE" "jni/$ABI/libass.so" > "$TMP"
else
  echo "需要 unzip 才能从 libass AAR 提取 jni/$ABI/libass.so" >&2
  exit 2
fi
[ -s "$TMP" ] || { echo "AAR 里没有 jni/$ABI/libass.so" >&2; rm -f "$TMP"; exit 3; }
mkdir -p "$DEST_DIR"
mv -f "$TMP" "$DEST"
echo "==> libass.so ${ABI}：${DEST}（$(du -h "$DEST" | cut -f1)）"
