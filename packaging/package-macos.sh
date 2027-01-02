#!/usr/bin/env bash
# tdeeeg macOS 打包：tdeeeg.app + dmg 安装镜像 + 绿色版 tar.gz。
#
# 布局与 Windows / Linux 一致：Contents/MacOS/tdeeeg + Contents/MacOS/bin/
# （原生依赖与双进程构建的 tdeeeg-core 都在这里）。资源不编进二进制：
# 整份 assets/ 放进 Contents/Resources/assets，由 src/assets.rs 按
# <exe>/../Resources/assets 查找。
#
# 用法：
#   packaging/package-macos.sh                    # 构建 + 打包（当前架构）
#   packaging/package-macos.sh --skip-build
#   TDJSON_DIR=/path/to/tdlib packaging/package-macos.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

VERSION="$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"
VERSION="${VERSION:-0.3.0-rc3}"
# CFBundleVersion 只接受数字段；预发布后缀（如 0.3.0-rc3）只保留在 CFBundleShortVersionString。
BUILD_VERSION="${VERSION%%-*}"
ARCH="$(uname -m)"
EXE="tdeeeg"
PROFILE_DIR="target/release"
DIST="$ROOT/dist"
BUNDLE="$DIST/tdeeeg.app"
TDJSON_DIR="${TDJSON_DIR:-}"

SKIP_BUILD=0
for arg in "$@"; do
  case "$arg" in
    --skip-build) SKIP_BUILD=1 ;;
    -h|--help) sed -n '2,9p' "$0"; exit 0 ;;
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

rm -rf "$BUNDLE"
mkdir -p "$BUNDLE/Contents/MacOS/bin" "$BUNDLE/Contents/Resources"
cp "$PROFILE_DIR/$EXE" "$BUNDLE/Contents/MacOS/$EXE"
cp "$ROOT/assets/app/icon.icns" "$BUNDLE/Contents/Resources/icon.icns"

# 运行时资源（资源不编进二进制）。落点必须是 Contents/Resources/assets：
# src/assets.rs 在 macOS 上会找 <exe>/../Resources/assets。
if [ ! -d "$ROOT/assets" ]; then
  echo "缺少资源目录 $ROOT/assets" >&2
  exit 1
fi
cp -a "$ROOT/assets" "$BUNDLE/Contents/Resources/assets"
echo "    Contents/Resources/assets/  <- assets（图标 / 字体 / TGS / shader / 模型 / 语言包）"

copy_native() {
  local name="$1"
  shift
  local candidate
  for candidate in "$@"; do
    if [ -n "$candidate" ] && [ -f "$candidate" ]; then
      cp "$candidate" "$BUNDLE/Contents/MacOS/bin/$name"
      echo "    bin/$name  <- $candidate"
      return 0
    fi
  done
  echo "WARN: bin/$name missing (optional)" >&2
}

echo "==> 收集原生依赖到 Contents/MacOS/bin/"
copy_native libtdjson.dylib \
  "$TDJSON_DIR/libtdjson.dylib" \
  "$ROOT/packaging/bin/macos-$ARCH/libtdjson.dylib" \
  "$ROOT/packaging/bin/libtdjson.dylib"
copy_native libtensorflowlite_c.dylib \
  "$PROFILE_DIR/bin/libtensorflowlite_c.dylib" \
  "$PROFILE_DIR/libtensorflowlite_c.dylib"

# 双进程构建（--features dual-process）才会产出的 core 辅助进程。放 Contents/MacOS/bin/，
# 直接落在 bundle 里，必须进签名顺序（见下面的 codesign 段）。缺失只告警、不失败。
if [ -f "$PROFILE_DIR/tdeeeg-core" ]; then
  cp "$PROFILE_DIR/tdeeeg-core" "$BUNDLE/Contents/MacOS/bin/tdeeeg-core"
  chmod 0755 "$BUNDLE/Contents/MacOS/bin/tdeeeg-core"
  echo "    bin/tdeeeg-core  <- $PROFILE_DIR/tdeeeg-core"
else
  echo "WARN: bin/tdeeeg-core missing (optional; cargo only builds it with --features dual-process)" >&2
fi

cat > "$BUNDLE/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>tdeeeg</string>
  <key>CFBundleDisplayName</key><string>tdeeeg</string>
  <key>CFBundleIdentifier</key><string>com.catmoecircle.tdeeeg</string>
  <key>CFBundleExecutable</key><string>$EXE</string>
  <key>CFBundleIconFile</key><string>icon.icns</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$BUILD_VERSION</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>LSApplicationCategoryType</key><string>public.app-category.social-networking</string>
</dict>
</plist>
EOF

# 未公证的本地构建：至少做 ad-hoc 签名，避免 Gatekeeper 直接说「已损坏」。
# 顺序必须先内后外：Contents/MacOS/bin/ 不是标准嵌套代码位置（Frameworks / PlugIns），
# --deep 不保证覆盖到，所以 bin/ 下的 tdeeeg-core 在整包签名前单独 ad-hoc 签一次。
# 现状仍是 --deep + ad-hoc，没有 Developer ID 签名，也没有公证（notarization）：
# 对外分发需要另行公证；届时 helper 与 bundle 的签名顺序保持下面的先内后外。
if command -v codesign >/dev/null 2>&1; then
  if [ -f "$BUNDLE/Contents/MacOS/bin/tdeeeg-core" ]; then
    codesign --force --sign - "$BUNDLE/Contents/MacOS/bin/tdeeeg-core" \
      || echo "WARN: ad-hoc codesign of Contents/MacOS/bin/tdeeeg-core failed" >&2
  fi
  codesign --force --deep --sign - "$BUNDLE" || echo "WARN: ad-hoc codesign failed" >&2
fi

cat > "$DIST/README-macos.txt" <<EOF
tdeeeg $VERSION (macOS $ARCH)

Drag tdeeeg.app into /Applications. UI resources live in
Contents/Resources/assets and are read from there; native dependencies live in
Contents/MacOS/bin/:

  assets/                        runtime resources (icons, fonts, TGS, language packs)
  bin/libtdjson.dylib            TDLib backend (without it the app runs in demo mode)
  bin/libtensorflowlite_c.dylib  on-device language detection
  bin/tdeeeg-core                helper process of the dual-process build (optional)

ASS subtitles use the system libass runtime (Homebrew: brew install libass).
Settings and TDLib data go to ~/Library/Application Support/tdeeeg.
This build is ad-hoc signed and not notarized; on first launch use
right-click > Open, or run: xattr -dr com.apple.quarantine tdeeeg.app
EOF

DMG_ROOT="$DIST/dmg"
rm -rf "$DMG_ROOT"
mkdir -p "$DMG_ROOT"
cp -R "$BUNDLE" "$DMG_ROOT/tdeeeg.app"
ln -s /Applications "$DMG_ROOT/Applications"
cp "$DIST/README-macos.txt" "$DMG_ROOT/README.txt"
DMG="$DIST/tdeeeg-$VERSION-macos-$ARCH.dmg"
rm -f "$DMG"
echo "==> dmg $DMG"
hdiutil create -volname "tdeeeg" -srcfolder "$DMG_ROOT" -ov -format UDZO "$DMG"

TARBALL="$DIST/tdeeeg-$VERSION-macos-$ARCH-portable.tar.gz"
rm -f "$TARBALL"
echo "==> 绿色版 $TARBALL"
tar -czf "$TARBALL" -C "$DIST" tdeeeg.app README-macos.txt

echo ''
echo "==> 完成（$VERSION, macos-${ARCH}）"
ls -lh "$DIST" | grep -E 'tdeeeg.*(dmg|tar.gz)$' || true
