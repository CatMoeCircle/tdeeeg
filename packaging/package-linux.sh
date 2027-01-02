#!/usr/bin/env bash
# tdeeeg Linux 打包：绿色版 tar.gz + .deb 安装包。
#
# 布局与 Windows 一致：可执行文件 + assets/（运行时资源）+ bin/（原生依赖；双进程构建的
# tdeeeg-core 也在 bin/）。资源不编进二进制，运行时由 src/assets.rs 从 <exe>/assets 读取。
#
# 用法：
#   packaging/package-linux.sh                    # 构建 + 打包
#   packaging/package-linux.sh --skip-build       # 复用已有 target/release
#   packaging/package-linux.sh --no-deb           # 只出绿色版
#   TDJSON_DIR=/path/to/tdlib packaging/package-linux.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

VERSION="$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"
VERSION="${VERSION:-0.3.0-rc3}"
# Debian 版本排序：预发布用 ~ 低于同号正式版（0.3.0~rc3 < 0.3.0）。
DEB_VERSION="${VERSION/-/\~}"
ARCH="$(uname -m)"
DEB_ARCH="$(dpkg --print-architecture 2>/dev/null || echo amd64)"
EXE="tdeeeg"
PROFILE_DIR="target/release"
DIST="$ROOT/dist"
STAGE="$DIST/tdeeeg-$VERSION-linux-$ARCH"
APP="$STAGE/tdeeeg"
TDJSON_DIR="${TDJSON_DIR:-}"

SKIP_BUILD=0
NO_DEB=0
for arg in "$@"; do
  case "$arg" in
    --skip-build) SKIP_BUILD=1 ;;
    --no-deb) NO_DEB=1 ;;
    -h|--help) sed -n '2,10p' "$0"; exit 0 ;;
    *) echo "unknown argument: $arg" >&2; exit 2 ;;
  esac
done

if [ "$SKIP_BUILD" = 0 ]; then
  echo "==> cargo build --release"
  cargo build --release
fi
if [ ! -x "$PROFILE_DIR/$EXE" ]; then
  echo "missing $PROFILE_DIR/$EXE; run without --skip-build" >&2
  exit 1
fi

rm -rf "$STAGE"
mkdir -p "$APP/bin"
cp "$PROFILE_DIR/$EXE" "$APP/$EXE"

# 运行时资源（资源不编进二进制）：整目录原样拷贝，改资源不必重新编译。
if [ ! -d "$ROOT/assets" ]; then
  echo "缺少资源目录 $ROOT/assets" >&2
  exit 1
fi
cp -a "$ROOT/assets" "$APP/assets"
echo "    assets/  <- assets（图标 / 字体 / TGS / shader / 模型 / 语言包）"

copy_native() {
  local name="$1"
  shift
  local candidate
  for candidate in "$@"; do
    if [ -n "$candidate" ] && [ -f "$candidate" ]; then
      cp "$candidate" "$APP/bin/$name"
      echo "    bin/$name  <- $candidate"
      return 0
    fi
  done
  echo "WARN: bin/$name missing (optional)" >&2
}

echo "==> 收集原生依赖到 bin/"
copy_native libtdjson.so \
  "$TDJSON_DIR/libtdjson.so" \
  "$ROOT/packaging/bin/linux-$ARCH/libtdjson.so" \
  "$ROOT/packaging/bin/libtdjson.so"
copy_native libtensorflowlite_c.so \
  "$PROFILE_DIR/bin/libtensorflowlite_c.so" \
  "$PROFILE_DIR/libtensorflowlite_c.so"

# 双进程构建（--features dual-process）才会产出的 core 辅助进程，和原生依赖一样放 bin/。
# 默认构建里 cargo 不产出它，所以缺失只告警、不失败；可执行位显式补 0755（跨机拷贝可能丢位）。
if [ -f "$PROFILE_DIR/tdeeeg-core" ]; then
  cp "$PROFILE_DIR/tdeeeg-core" "$APP/bin/tdeeeg-core"
  chmod 0755 "$APP/bin/tdeeeg-core"
  echo "    bin/tdeeeg-core  <- $PROFILE_DIR/tdeeeg-core"
else
  echo "WARN: bin/tdeeeg-core missing (optional; cargo only builds it with --features dual-process)" >&2
fi

cat > "$APP/README.txt" <<EOF
tdeeeg $VERSION (Linux $ARCH, portable)

Run ./tdeeeg. UI resources (icons, fonts, TGS animations, shaders, language
packs, language model) live in assets/ and are read from there; native
dependencies live in bin/ and are loaded automatically:

  assets/                     runtime resources (must stay next to the exe)
  bin/libtdjson.so            TDLib backend (without it the app runs in demo mode)
  bin/libtensorflowlite_c.so  on-device language detection for translation gating
  bin/tdeeeg-core             helper process of the dual-process build (optional)

ASS subtitles use the system libass runtime (Debian/Ubuntu: libass9; e.g. apt install libass9).
Settings and TDLib data go to ~/.local/share/tdeeeg.
The folder is self-contained: copy or delete it as a whole.
EOF

TARBALL="$DIST/tdeeeg-$VERSION-linux-$ARCH-portable.tar.gz"
rm -f "$TARBALL"
echo "==> 绿色版 $TARBALL"
tar -czf "$TARBALL" -C "$DIST" "tdeeeg-$VERSION-linux-$ARCH"

if [ "$NO_DEB" = 0 ]; then
  echo "==> .deb 安装包"
  DEB_ROOT="$DIST/deb/tdeeeg_${VERSION}_${DEB_ARCH}"
  rm -rf "$DEB_ROOT"
  install -d "$DEB_ROOT/DEBIAN"
  install -d "$DEB_ROOT/usr/lib/tdeeeg"
  install -d "$DEB_ROOT/usr/bin"
  install -d "$DEB_ROOT/usr/share/applications"
  install -d "$DEB_ROOT/usr/share/icons/hicolor/512x512/apps"
  cp -a "$APP/." "$DEB_ROOT/usr/lib/tdeeeg/"
  ln -sf "../lib/tdeeeg/$EXE" "$DEB_ROOT/usr/bin/tdeeeg"
  cp "$ROOT/packaging/linux/tdeeeg.desktop" "$DEB_ROOT/usr/share/applications/tdeeeg.desktop"
  cp "$ROOT/assets/app/icon-512.png" "$DEB_ROOT/usr/share/icons/hicolor/512x512/apps/tdeeeg.png"

  cat > "$DEB_ROOT/DEBIAN/control" <<EOF
Package: tdeeeg
Version: $DEB_VERSION
Section: net
Priority: optional
Architecture: $DEB_ARCH
Maintainer: CatMoeCircle <noreply@catmoecircle.com>
Installed-Size: $(du -sk "$DEB_ROOT/usr" | cut -f1)
Depends: libgl1, libxkbcommon0, libx11-6, libass9
Recommends: fonts-noto-cjk
Description: tdeeeg - Telegram desktop client (native egui)
 A native Rust/egui Telegram desktop client backed by TDLib via tdjson.
EOF

  DEB_FILE="$DIST/tdeeeg-${VERSION}-linux-${ARCH}.deb"
  rm -f "$DEB_FILE"
  dpkg-deb --build --root-owner-group "$DEB_ROOT" "$DEB_FILE"
  echo "    $DEB_FILE"
fi

echo ''
echo "==> 完成（$VERSION, linux-${ARCH}）"
ls -lh "$DIST" | grep -E 'tdeeeg.*(tar.gz|deb)$' || true
