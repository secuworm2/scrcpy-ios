#!/bin/bash
# Generates THIRD_PARTY_LICENSES.txt and copies license texts for everything bundled in dist/scrcpy-ios.
# Run in an MSYS2 UCRT64 shell:  bash scripts/gen-notice.sh <dist dir>
set -euo pipefail
export LC_ALL=C
DIST="$1"
UX="$DIST/uxplay"
OUT="$DIST/THIRD_PARTY_LICENSES.txt"
LIC="$DIST/licenses"
mkdir -p "$LIC"

# DLLs replaced by the custom minimal FFmpeg build (not the MSYS2 package contents)
is_custom_ffmpeg() { case "$1" in avcodec-63.dll|avfilter-12.dll|avformat-63.dll|avutil-61.dll) return 0;; *) return 1;; esac; }

declare -A pkgs=()
for f in "$UX"/*.dll "$UX"/lib/gstreamer-1.0/*.dll; do
  b="$(basename "$f")"
  is_custom_ffmpeg "$b" && continue
  src="/ucrt64/bin/$b"
  [ -f "/ucrt64/lib/gstreamer-1.0/$b" ] && src="/ucrt64/lib/gstreamer-1.0/$b"
  pkg="$(pacman -Qoq "$src" 2>/dev/null || true)"
  [ -n "$pkg" ] && pkgs["$pkg"]=1
done
# uxplay.exe itself was built from source (see below); its static deps are the libs above.

{
  echo "THIRD-PARTY SOFTWARE IN THIS PACKAGE"
  echo "===================================="
  echo
  echo "scrcpy-ios (launcher)  GPL-3.0-or-later   Copyright (C) 2026 SECUWORM, see LICENSE"
  echo "UxPlay 1.74            GPL-3.0            https://github.com/FDH2/UxPlay"
  echo "  (modified at commit 4e95a9e with the patches in scrcpy-ios's patches/ folder: an AAC decoder fallback"
  echo "   so libav is no longer required at startup, and mouse events on the video window printed for the"
  echo "   launcher. Source: https://github.com/secuworm2/scrcpy-ios, scripts/setup-uxplay.sh)"
  echo
  if [ -f "$DIST/tools/ios.exe" ]; then
    echo "go-ios                 MIT                https://github.com/danielpaulus/go-ios   (tools/ios.exe, used by --touch)"
    echo
  fi
  echo "FFmpeg 9.0.2 (custom minimal build)  LGPL-2.1-or-later   https://ffmpeg.org"
  echo "  Files: avcodec-63.dll avfilter-12.dll avformat-63.dll avutil-61.dll"
  echo "  Built unmodified from the official ffmpeg-9.0.2 source with scripts/build-ffmpeg-min.sh"
  echo "  (shared libraries, only the aac/alac decoders and a few filters enabled, no GPL/nonfree components)."
  echo "  You may replace these DLLs with any ABI-compatible FFmpeg 9.0.x build."
  echo
  echo "MSYS2 packages (binaries copied unmodified from https://www.msys2.org / packages.msys2.org)"
  echo "-------------------------------------------------------------------------------------------"
  for pkg in $(printf '%s\n' "${!pkgs[@]}" | sort); do
    ver="$(pacman -Qi "$pkg" | sed -n 's/^Version *: *//p' | head -1)"
    lic="$(pacman -Qi "$pkg" | sed -n 's/^Licenses *: *//p' | head -1 | sed 's/spdx://g')"
    printf '%-46s %-26s %s\n' "${pkg#mingw-w64-ucrt-x86_64-}" "$ver" "$lic"
    short="${pkg#mingw-w64-ucrt-x86_64-}"
    if [ -d "/ucrt64/share/licenses/$short" ]; then
      mkdir -p "$LIC/$short"
      cp -r "/ucrt64/share/licenses/$short/." "$LIC/$short/"
    fi
  done
  echo
  echo "License texts of the packages above are in the 'licenses' folder where the package provides them."
  echo "Source code for all MSYS2 packages is available from the MSYS2 package repository."
} > "$OUT"

cp "$(dirname "$0")/../third_party/uxplay/src/LICENSE" "$LIC/UxPlay-GPL-3.0.txt" 2>/dev/null || true
# Packages that ship no license file here (GStreamer, FFmpeg, libplist, ...) are LGPL-2.1+ / GPL-2.0+: include the common LGPL text.
if [ -f /ucrt64/share/licenses/cairo/COPYING-LGPL-2.1 ]; then
  cp /ucrt64/share/licenses/cairo/COPYING-LGPL-2.1 "$LIC/LGPL-2.1.txt"
  echo "LGPL-2.1.txt applies to GStreamer, gst-plugins-*, gst-libav, glib2, libplist and the bundled FFmpeg." >> "$OUT"
fi
echo "wrote $OUT ($(wc -l < "$OUT") lines), $(find "$LIC" -type f | wc -l) license files"
