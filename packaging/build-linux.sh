#!/usr/bin/env bash
# 一键构建 Linux 包：宿主 FFmpeg（下载 + 编译）→ cargo build → tar.gz / .deb。
#
#   packaging/build-linux.sh                # 全流程
#   packaging/build-linux.sh --skip-ffmpeg  # 复用 target/ffmpeg-host-<ver>/
#   packaging/build-linux.sh --no-deb       # 只出绿色版（透传给 package-linux.sh）
#
# 其它参数（--skip-build 等）原样交给 packaging/package-linux.sh。
# 注意：本脚本在本仓库的 Windows 开发机上只做过语法检查，未在 Linux 实机跑过（H7）。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

SKIP_FFMPEG=0
FORCE_FFMPEG=0
PASSTHRU=()
while [ $# -gt 0 ]; do
  case "$1" in
    --skip-ffmpeg) SKIP_FFMPEG=1; shift ;;
    --force-ffmpeg) FORCE_FFMPEG=1; shift ;;
    --ffmpeg-dir) FFMPEG_DIR="${2:?--ffmpeg-dir 需要目录}"; shift 2 ;;
    -h|--help) sed -n '2,11p' "${BASH_SOURCE[0]}"; exit 0 ;;
    *) PASSTHRU+=("$1"); shift ;;
  esac
done

FFMPEG_VERSION="${FFMPEG_VERSION:-9.1}"
FF_VERSION_TAG="$(printf '%s' "$FFMPEG_VERSION" | tr -d '.')"

if [ -n "${FFMPEG_DIR:-}" ] && [ ! -f "$FFMPEG_DIR/lib/libavcodec.a" ]; then
  echo "!! 忽略 FFMPEG_DIR=${FFMPEG_DIR}（没有 lib/libavcodec.a）" >&2
  FFMPEG_DIR=""
fi
# 旧缓存没有 libavfilter.a（ASS 字幕需要 avfilter 内置 libass）：忽略它，让下面
# build-host.sh 重新 configure/编译，避免链接不到 avfilter_* 符号。
if [ -n "${FFMPEG_DIR:-}" ] && [ -f "$FFMPEG_DIR/lib/libavcodec.a" ] && [ ! -f "$FFMPEG_DIR/lib/libavfilter.a" ]; then
  echo "!! 忽略旧 FFMPEG_DIR=${FFMPEG_DIR}（没有 lib/libavfilter.a；ASS 字幕需要 avfilter + libass，将重新编译）" >&2
  FFMPEG_DIR=""
fi
if [ -z "${FFMPEG_DIR:-}" ]; then
  FFMPEG_DIR="$ROOT/target/ffmpeg-host-$FF_VERSION_TAG"
fi

if [ "$SKIP_FFMPEG" = 1 ]; then
  echo "==> 跳过 FFmpeg 编译（--skip-ffmpeg），使用：$FFMPEG_DIR"
  [ -f "$FFMPEG_DIR/lib/libavcodec.a" ] || {
    echo "$FFMPEG_DIR/lib/libavcodec.a 不存在；去掉 --skip-ffmpeg 让脚本现编" >&2; exit 1; }
  [ -f "$FFMPEG_DIR/lib/libavfilter.a" ] || {
    echo "$FFMPEG_DIR/lib/libavfilter.a 不存在（旧缓存缺少 avfilter + libass；ASS 字幕需要）；去掉 --skip-ffmpeg 让脚本重新编译" >&2; exit 1; }
else
  EXTRA=()
  [ "$FORCE_FFMPEG" = 1 ] && EXTRA+=("--force")
  PREFIX="$FFMPEG_DIR" bash packaging/ffmpeg/build-host.sh "${EXTRA[@]+"${EXTRA[@]}"}"
fi

export FFMPEG_DIR
echo
echo "==> 打包（FFMPEG_DIR=${FFMPEG_DIR}）"
bash packaging/package-linux.sh ${PASSTHRU[@]+"${PASSTHRU[@]}"}
