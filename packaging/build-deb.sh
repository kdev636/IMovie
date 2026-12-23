#!/usr/bin/env bash
# Builds a Debian package for Clipwright (amd64). Output: dist/clipwright_<version>_<arch>.deb
set -euo pipefail

VERSION="${VERSION:-0.1.0-1}"
ARCH="$(dpkg --print-architecture)"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PKG="clipwright_${VERSION}_${ARCH}"
STAGE="$ROOT/dist/stage/$PKG"

cd "$ROOT"
cargo build --release -p clipwright-app

rm -rf "$STAGE"
install -Dm755 target/release/clipwright "$STAGE/usr/bin/clipwright"
install -Dm644 packaging/clipwright.desktop "$STAGE/usr/share/applications/clipwright.desktop"
install -Dm644 README.md "$STAGE/usr/share/doc/clipwright/README.md"
install -Dm644 docs/PLAN.md "$STAGE/usr/share/doc/clipwright/PLAN.md"
gzip -9n -c packaging/changelog > "$STAGE/usr/share/doc/clipwright/changelog.gz"
install -Dm644 packaging/copyright "$STAGE/usr/share/doc/clipwright/copyright"

SIZE_KB="$(du -sk "$STAGE/usr" | cut -f1)"
mkdir -p "$STAGE/DEBIAN"
cat > "$STAGE/DEBIAN/control" <<CONTROL
Package: clipwright
Version: ${VERSION}
Section: video
Priority: optional
Architecture: ${ARCH}
Installed-Size: ${SIZE_KB}
Maintainer: Clipwright contributors <noreply@example.invalid>
Depends: ffmpeg, libavformat60 | libavformat-dev, libavcodec60, libavutil58, libswscale7, libxkbcommon0, libxkbcommon-x11-0, libgl1, libegl1, libx11-xcb1, libxcursor1, libxi6, libxrandr2, libxinerama1
Homepage: https://github.com/kdev636/IMovie
Description: free, open-source video editor
 Clipwright is a desktop video editor for Linux. It has a media bin, a
 viewer with a CPU effects preview, a main track with transitions, an overlay
 track with chroma key and opacity, title and colour cards, keyframed
 effects, clip gain and fades, and FFmpeg export with optional loudness
 normalisation to -16 LUFS.
CONTROL

mkdir -p dist
dpkg-deb --build --root-owner-group "$STAGE" "dist/$PKG.deb"
echo "Built dist/$PKG.deb"
