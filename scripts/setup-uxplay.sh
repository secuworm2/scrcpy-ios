#!/bin/bash
# Fetches UxPlay at the pinned commit, applies our patch and builds uxplay.exe.
# Run in an MSYS2 UCRT64 shell:  bash scripts/setup-uxplay.sh
set -euo pipefail
UXPLAY_REPO="https://github.com/FDH2/UxPlay.git"
UXPLAY_COMMIT="4e95a9ec013c52d8555d88dbc55abe346e94d56e"   # 2026-10-16, UxPlay 1.74

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SRC="$ROOT/third_party/uxplay/src"

if [ ! -d "$SRC/.git" ]; then
  mkdir -p "$(dirname "$SRC")"
  git clone "$UXPLAY_REPO" "$SRC"
fi
cd "$SRC"
git fetch --quiet origin "$UXPLAY_COMMIT" 2>/dev/null || git fetch --quiet origin
git checkout --quiet --force "$UXPLAY_COMMIT"
git reset --quiet --hard "$UXPLAY_COMMIT"
for p in "$ROOT"/patches/*.patch; do
  echo "applying $(basename "$p")"
  git apply "$p"
done

mkdir -p build && cd build
# NO_MARCH_NATIVE: UxPlay defaults to -march=native, which bakes in the build machine's CPU features
# (e.g. AVX-512) and crashes elsewhere with 0xc000001d (illegal instruction).
cmake -G Ninja -DNO_MARCH_NATIVE=ON ..
ninja
ls -l uxplay.exe
