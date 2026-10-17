#!/bin/bash
# Builds a minimal LGPL FFmpeg (AAC incl. AAC-ELD, ALAC only) with the same ABI/sonames as the
# MSYS2 ffmpeg 9.0.x package, so MSYS2's gst-libav plugin can use it in place of the full FFmpeg.
# Run in an MSYS2 UCRT64 shell:  bash scripts/build-ffmpeg-min.sh
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BASE="$ROOT/third_party/ffmpeg-min"
SRC="$BASE/ffmpeg-9.0.2"
OUT="$BASE/out"

if [ ! -d "$SRC" ]; then
  mkdir -p "$BASE"
  [ -f "$BASE/ffmpeg-9.0.2.tar.xz" ] || curl -fL -o "$BASE/ffmpeg-9.0.2.tar.xz" https://ffmpeg.org/releases/ffmpeg-9.0.2.tar.xz
  tar -C "$BASE" -xf "$BASE/ffmpeg-9.0.2.tar.xz"
fi

cd "$SRC"
make distclean >/dev/null 2>&1 || true
./configure \
  --prefix="$OUT" --arch=x86_64 --target-os=mingw32 \
  --enable-shared --disable-static --disable-programs --disable-doc --disable-debug \
  --disable-autodetect --disable-network --disable-everything \
  --enable-small --enable-lto \
  --enable-decoder=aac,aac_fixed,aac_latm,alac \
  --enable-parser=aac,aac_latm \
  --enable-filter=buffer,buffersink,format,null,yadif,scale,aformat,anull \
  --enable-avcodec --enable-avformat --enable-avfilter --enable-avutil \
  --disable-swscale --disable-swresample
make -j"$(nproc)"
make install
ls -l "$OUT/bin"
