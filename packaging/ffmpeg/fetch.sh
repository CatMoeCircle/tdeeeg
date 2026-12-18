#!/usr/bin/env bash
# 通用下载器：给构建脚本用（FFmpeg 源码 / Windows 开发包 / TDLib 运行时）。
#
# 只做三件事：下载到缓存目录、校验 sha256、解压到目标目录。被其它脚本 source 使用：
#
#   . "$(dirname "$0")/fetch.sh"
#   fetch_archive ffmpeg-9.1.tar.xz "$URL" "$SHA256" "$ROOT/target/ffsrc"
#
# 约定：
# - 缓存放在 target/.cache/<cache_key>/，重复构建不再重复下载；
# - sha256 传 "-" 表示不校验（首次下载会打印实际哈希，方便之后固定下来）；
# - 下载失败会重试 3 次，仍然失败就返回非 0，由调用方决定怎么报错。
set -euo pipefail

FETCH_CACHE="${FETCH_CACHE:-}"

fetch_log() { printf '%s\n' "$*" >&2; }

# Lowercase without bash 4 ${var,,} (macOS ships bash 3.2).
fetch_lower() { printf '%s' "$1" | tr '[:upper:]' '[:lower:]'; }

# sha256 <file> -> 十六进制字符串（Linux / macOS / Git-Bash 三种工具都兼容）
fetch_sha256() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d' ' -f1
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | cut -d' ' -f1
  else
    fetch_log "!! 没有 sha256sum / shasum，无法校验 $1"
    return 1
  fi
}

# fetch_file <url> <目标文件> [sha256|-]
# 下载到目标文件（已存在且校验通过就跳过）。返回 0 表示文件可用。
fetch_file() {
  local url="$1" dest="$2" want="${3:--}"
  mkdir -p "$(dirname "$dest")"
  if [ -f "$dest" ]; then
    if [ "$want" = "-" ]; then
      fetch_log "==> 复用已下载：$dest"
      return 0
    fi
    local have
    have="$(fetch_sha256 "$dest" || true)"
    if [ "$(fetch_lower "$have")" = "$(fetch_lower "$want")" ]; then
      fetch_log "==> 复用已下载（sha256 匹配）：$dest"
      return 0
    fi
    fetch_log "!! 缓存文件 sha256 不匹配，重新下载：$dest"
    rm -f "$dest"
  fi

  local tmp="$dest.part"
  local attempt
  for attempt in 1 2 3; do
    rm -f "$tmp"
    fetch_log "==> 下载（第 $attempt 次）$url"
    if command -v curl >/dev/null 2>&1; then
      if curl -fL --retry 2 --connect-timeout 20 --speed-time 60 --speed-limit 1024 \
              -o "$tmp" "$url"; then
        break
      fi
    elif command -v wget >/dev/null 2>&1; then
      if wget -O "$tmp" --tries=1 --timeout=60 "$url"; then
        break
      fi
    else
      fetch_log "!! 需要 curl 或 wget 才能下载"
      return 2
    fi
    fetch_log "!! 下载失败，等 3 秒重试：$url"
    sleep 3
  done
  [ -s "$tmp" ] || { fetch_log "!! 下载失败：$url"; rm -f "$tmp"; return 2; }

  if [ "$want" != "-" ]; then
    local have
    have="$(fetch_sha256 "$tmp")"
    if [ "$(fetch_lower "$have")" != "$(fetch_lower "$want")" ]; then
      fetch_log "!! sha256 不匹配：期望 ${want}，实际 $have"
      fetch_log "   文件：${tmp}（已保留，便于排查）"
      return 3
    fi
  else
    fetch_log "==> 未固定 sha256；实际值：$(fetch_sha256 "$tmp")"
  fi
  mv -f "$tmp" "$dest"
  fetch_log "==> 完成：${dest}（$(du -h "$dest" | cut -f1)）"
}

# fetch_archive <url> <文件名> <sha256|-> <缓存目录> [解压目标目录]
# 下载到 <缓存目录>/<文件名>；给了第 5 个参数就解压到它（已存在跳过）。
# 解压后把「唯一顶层目录」的路径打印到 stdout（没有唯一顶层目录时打印解压目录本身）。
fetch_archive() {
  local url="$1" name="$2" sha="${3:--}" cache="$4" extract_to="${5:-}"
  local archive="$cache/$name"
  fetch_file "$url" "$archive" "$sha" >&2 || return $?

  if [ -z "$extract_to" ]; then
    printf '%s\n' "$archive"
    return 0
  fi
  if [ -d "$extract_to" ] && [ -n "$(ls -A "$extract_to" 2>/dev/null || true)" ]; then
    fetch_log "==> 复用已解压：$extract_to"
  else
    mkdir -p "$extract_to"
    fetch_log "==> 解压 $name -> $extract_to"
    case "$name" in
      *.zip)
        if command -v unzip >/dev/null 2>&1; then
          unzip -q -o "$archive" -d "$extract_to"
        elif command -v powershell >/dev/null 2>&1; then
          local win_zip win_dest
          win_zip="$(cygpath -m "$archive" 2>/dev/null || printf '%s' "$archive")"
          win_dest="$(cygpath -m "$extract_to" 2>/dev/null || printf '%s' "$extract_to")"
          powershell -NoProfile -Command \
            "Expand-Archive -LiteralPath '$win_zip' -DestinationPath '$win_dest' -Force" >&2
        else
          fetch_log "!! 需要 unzip 才能解压 $name"
          return 2
        fi
        ;;
      *.tar.xz) tar -xf "$archive" -C "$extract_to" ;;
      *.tar.gz|*.tgz) tar -xzf "$archive" -C "$extract_to" ;;
      *) fetch_log "!! 不认识的压缩格式：$name"; return 2 ;;
    esac
  fi
  local entries
  entries="$(find "$extract_to" -mindepth 1 -maxdepth 1 | wc -l | tr -d ' ')"
  if [ "$entries" = "1" ] && [ -d "$(find "$extract_to" -mindepth 1 -maxdepth 1 | head -n1)" ]; then
    find "$extract_to" -mindepth 1 -maxdepth 1 | head -n1
  else
    printf '%s\n' "$extract_to"
  fi
}
