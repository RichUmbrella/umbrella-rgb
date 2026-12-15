#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# Build Umbrella RGB as a single x86_64 AppImage.
#
#   scripts/build-appimage.sh            -> dist/Umbrella_RGB-<version>-x86_64.AppImage
#
# Uses appimagetool (downloaded once into .cache/appimage/ if not on PATH).
# For the widest compatibility build on the oldest distro you support
# (CI uses Ubuntu 22.04, glibc 2.35): the AppImage then runs on Ubuntu 22.04+,
# current Fedora and Arch with no extra packages.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
ARCH=x86_64
VERSION="$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"(.*)".*/\1/')"
CACHE="$ROOT/.cache/appimage"
APPDIR="$ROOT/target/AppDir"
OUT="$ROOT/dist/Umbrella_RGB-${VERSION}-${ARCH}.AppImage"
TOOL_URL="https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage"
RUNTIME_URL="https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-x86_64"

echo "==> Building release binary"
cargo build --release --locked -p umbrella-rgb
BIN="$ROOT/target/release/umbrella-rgb"

echo "==> Assembling AppDir"
rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/lib" "$APPDIR/usr/share/applications" \
         "$APPDIR/usr/share/icons/hicolor/256x256/apps" "$APPDIR/usr/share/metainfo" \
         "$APPDIR/usr/share/umbrella-rgb"
install -m 0755 "$BIN" "$APPDIR/usr/bin/umbrella-rgb"
install -m 0644 packaging/umbrella-rgb.desktop "$APPDIR/usr/share/applications/umbrella-rgb.desktop"
install -m 0644 packaging/umbrella-rgb.png "$APPDIR/usr/share/icons/hicolor/256x256/apps/umbrella-rgb.png"
install -m 0644 packaging/org.umbrellargb.UmbrellaRGB.metainfo.xml "$APPDIR/usr/share/metainfo/"
install -m 0755 packaging/umbrella-rgb-setup.sh "$APPDIR/usr/share/umbrella-rgb/"
install -m 0644 LICENSE "$APPDIR/usr/share/umbrella-rgb/LICENSE"
install -m 0644 packaging/umbrella-rgb.desktop packaging/umbrella-rgb.png "$APPDIR/"
ln -sf umbrella-rgb.png "$APPDIR/.DirIcon"

# Bundle shared libraries the binary links to, except the base system ones
# every distro has (glibc, libgcc, graphics drivers, X11/Wayland, fontconfig,
# which must come from the host to match its drivers and config).
EXCLUDE='^(linux-vdso|ld-linux|libc\.|libm\.|libdl\.|librt\.|libpthread\.|libgcc_s\.|libstdc\+\+\.|libGL|libEGL|libGLX|libGLdispatch|libgbm|libdrm|libX|libxcb|libwayland|libxkbcommon|libfontconfig|libfreetype|libexpat|libz\.|libdbus-1|libudev|libsystemd)'
# Only the binary's direct dependencies: bundling what system libraries pull in
# (freetype's harfbuzz, glib, ...) would override the host's own copies.
needed="$(readelf -d "$BIN" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p')"
ldd "$BIN" | awk '/=> \//{print $1, $3}' | while read -r name lib; do
    if grep -qxF "$name" <<<"$needed" && [[ ! "$name" =~ $EXCLUDE ]]; then
        echo "    bundling $name"
        install -m 0644 "$lib" "$APPDIR/usr/lib/"
    fi
done

# The binary runs only where glibc is at least as new as the one it was built against.
GLIBC_MAX="$(objdump -T "$BIN" | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1 | cut -d_ -f2)"
echo "    needs glibc >= $GLIBC_MAX"
if [ "$(printf '%s\n2.35\n' "$GLIBC_MAX" | sort -V | tail -1)" != "2.35" ]; then
    echo "WARNING: this AppImage needs glibc $GLIBC_MAX, so it will not start on Ubuntu 22.04," >&2
    echo "         Debian 12 or other older distros. Release builds come from CI (Ubuntu 22.04)." >&2
fi

cat > "$APPDIR/AppRun" <<'EOF'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
export LD_LIBRARY_PATH="$HERE/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
exec "$HERE/usr/bin/umbrella-rgb" "$@"
EOF
chmod 0755 "$APPDIR/AppRun"
# Source files may be private (0600); everything in the image must be world-readable.
chmod -R a+rX "$APPDIR"

echo "==> Getting appimagetool"
mkdir -p "$CACHE"
TOOL="$(command -v appimagetool || true)"
if [ -z "$TOOL" ]; then
    TOOL="$CACHE/appimagetool-x86_64.AppImage"
    [ -x "$TOOL" ] || { curl -fsSL -o "$TOOL" "$TOOL_URL"; chmod +x "$TOOL"; }
fi
RUNTIME="$CACHE/runtime-x86_64"
[ -s "$RUNTIME" ] || curl -fsSL -o "$RUNTIME" "$RUNTIME_URL"

echo "==> Packing AppImage"
mkdir -p "$(dirname "$OUT")"
# appimagetool is itself an AppImage; extract-and-run avoids needing FUSE here.
ARCH=$ARCH APPIMAGE_EXTRACT_AND_RUN=1 "$TOOL" --no-appstream --runtime-file "$RUNTIME" "$APPDIR" "$OUT"
chmod +x "$OUT"
echo "==> $OUT"
ls -l "$OUT"
