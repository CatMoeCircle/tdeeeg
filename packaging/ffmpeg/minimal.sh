# Shared FFmpeg 9.1 component whitelist for all platforms.
#
# The app decodes media in-process (video player, video wallpapers, audio tracks,
# subtitles, WebM stickers, HTTP/HTTPS/RTMP/RTSP streams). Everything else is
# disabled by configure --disable-everything. Keep this list in sync with the
# codec names in src/media/ffmpeg_decoder.rs and the platforms' own additions.
#
# Sourced by build-host.sh, build-windows.sh and build-android.sh.
# rv40 is not a target codec; its dsp object defines ff_rv40_bias, which the
# x86 H.264 chroma asm object references, so disabling rv40 breaks linking.
FFMPEG_MINIMAL_VIDEO_DECODERS="h264,hevc,av1,vp8,vp9,mpeg4,mpeg2video,h263,h263p,h263i,vc1,theora,rv40"
FFMPEG_MINIMAL_AUDIO_DECODERS="aac,aac_latm,ac3,eac3,dca,opus,vorbis,flac,alac,mp3,mp3float,pcm_s16le,pcm_s16be,pcm_u8,pcm_s24le,pcm_s24be,pcm_s32le,pcm_s32be,pcm_f32le,pcm_f32be,pcm_mulaw,pcm_alaw,adpcm_ima_wav,adpcm_ms,wmav1,wmav2"
FFMPEG_MINIMAL_SUBTITLE_DECODERS="ass,ssa,subrip,webvtt,movtext"
FFMPEG_MINIMAL_DEMUXERS="mov,matroska,ogg,mp3,flac,wav,aac,mpegts,mpegps,avi,flv,hls,rtsp,rtp,sdp,webvtt,srt,ass"
FFMPEG_MINIMAL_PARSERS="h264,hevc,av1,vp8,vp9,mpeg4video,mpegvideo,vc1,h263,aac,aac_latm,ac3,opus,vorbis,flac,mpegaudio,dca"
FFMPEG_MINIMAL_PROTOCOLS="file,http,https,tcp,tls,udp,rtp,rtmp,rtmps,crypto,data,cache"
# atempo: playback speed without changing pitch (WSOLA); aformat/abuffer/abuffersink are
# built-in audio graph endpoints and need no explicit entry.
FFMPEG_MINIMAL_FILTERS="ass,scale,format,atempo"
# Marker placed in <prefix>/lib so a build with old/full flags is never reused
# after this whitelist changes. Also travels with the ccache-style artifact caches.
FFMPEG_MINIMAL_MARKER=".ffmpeg-minimal-v3"
