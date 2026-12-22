#!/usr/bin/env bash
# Puts the engine in the Android project, before `tauri android build`:
#   WORK=… ABI=arm64-v8a android/jni.sh
# Android only unpacks, and only lets run, files named like libraries.
set -euo pipefail
WORK=${WORK:-$HOME/android-build}
ABI=${ABI:-arm64-v8a}
E=$WORK/$ABI/engine
D=$(cd "$(dirname "$0")/.." && pwd)/src-tauri/gen/android/app/src/main/jniLibs/$ABI
mkdir -p "$D"
for t in "$E"/hugin/bin/* "$E"/ffmpeg/bin/*; do cp "$t" "$D/lib$(basename "$t").so"; done
cp "$E/hugin/data/celeste.model" "$D/libceleste_model.so"
ls "$D"
