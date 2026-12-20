#!/usr/bin/env bash
# Android 的 WebM 贴纸解码依赖链接进 FFmpeg 的 libvpx-vp9：Telegram 把 alpha
# 放在 VP9 的 BlockAdditional 里，FFmpeg 原生 vp9 解码器会丢掉透明通道。
#
# 仅检查 libavcodec.a / libvpx.a 是否存在会放过旧产物：libvpx.a 可以被复制进
# 前缀，但 libavcodec.a 里的解码器仍是上次没启用 libvpx 的配置。这里直接查
# 静态库中注册的解码器符号，供构建与打包脚本共用。

ffmpeg_android_has_libvpx_vp9() {
  local lib_dir="${1%/}/lib"
  [ -f "$lib_dir/libavcodec.a" ] &&
    [ -f "$lib_dir/libvpx.a" ] &&
    grep -aq 'ff_libvpx_vp9_decoder' "$lib_dir/libavcodec.a"
}
