#!/usr/bin/env bash
# Everything, from the sources to $WORK/$ABI/engine (layout known by engine.rs).
set -euo pipefail
export WORK=${WORK:-$HOME/android-build} ABI=${ABI:-arm64-v8a}
HERE=$(cd "$(dirname "$0")" && pwd)
"$HERE/fetch-sources.sh"
"$HERE/build-deps.sh"
"$HERE/build-engine.sh"
"$HERE/build-ffmpeg.sh"
B=$WORK/$ABI/build E=$WORK/$ABI/engine
STRIP=$(ls "$WORK"/android-ndk-*/toolchains/llvm/prebuilt/*/bin/llvm-strip | tail -1)
rm -rf "$E"
mkdir -p "$E/hugin/bin" "$E/hugin/data" "$E/ffmpeg/bin"
for t in pto_gen cpfind cpclean linefind autooptimiser pano_modify nona verdandi; do "$STRIP" -o "$E/hugin/bin/$t" "$B/engine/$t"; done
"$STRIP" -o "$E/hugin/bin/enblend" "$B/enblend/src/enblend"
"$STRIP" -o "$E/ffmpeg/bin/ffmpeg" "$B/ffmpeg/ffmpeg"
cp "$WORK/src/hugin/src/celeste/data/celeste.model" "$E/hugin/data/"
du -sh "$E"
