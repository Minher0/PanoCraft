#!/usr/bin/env bash
# Puts the engine in the Android project, before `tauri android build`:
#   WORK=… ABI=arm64-v8a android/jni.sh
# Android only unpacks, and only lets run, files named like libraries.
set -euo pipefail
WORK=${WORK:-$HOME/android-build}
ABI=${ABI:-arm64-v8a}
ORT=1.24.3
E=$WORK/$ABI/engine
D=$(cd "$(dirname "$0")/.." && pwd)/src-tauri/gen/android/app/src/main/jniLibs/$ABI
mkdir -p "$D" "$WORK/ort-$ABI"
for t in "$E"/hugin/bin/* "$E"/ffmpeg/bin/*; do cp "$t" "$D/lib$(basename "$t").so"; done
cp "$E/hugin/data/celeste.model" "$D/libceleste_model.so"
if [ ! -f "$WORK/ort-$ABI/libonnxruntime.so" ]; then
  [ -f "$WORK/ort.aar" ] || curl -fsSL --retry 3 -o "$WORK/ort.aar" "https://repo1.maven.org/maven2/com/microsoft/onnxruntime/onnxruntime-android/$ORT/onnxruntime-android-$ORT.aar"
  unzip -oqj "$WORK/ort.aar" "jni/$ABI/libonnxruntime.so" -d "$WORK/ort-$ABI"
fi
cp "$WORK/ort-$ABI/libonnxruntime.so" "$D/"
ls "$D"
