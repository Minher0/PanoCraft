#!/usr/bin/env bash
# APK of the trial, without Gradle:
#   SDK=… WORK=… ABI=arm64-v8a android/app/build.sh out.apk
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
WORK=${WORK:-$HOME/android-build}
SDK=${SDK:-${ANDROID_HOME:-$WORK/sdk}}
ABI=${ABI:-arm64-v8a}
ENGINE=${ENGINE:-$WORK/$ABI/engine}
case $ABI in arm64-v8a) TRIPLE=aarch64-linux-android ;; x86_64) TRIPLE=x86_64-linux-android ;; esac
NDK=${NDK:-$(ls -d "$WORK"/android-ndk-*/ | tail -1)}
KEY=${KEY:-$WORK/essai.keystore}
API=29
APK=$(realpath -m "$1")
BT=$(ls -d "$SDK"/build-tools/* | sort -V | tail -1)
JAR=$(ls -d "$SDK"/platforms/android-* | sort -V | tail -1)/android.jar
BIN=$(ls -d "${NDK%/}"/toolchains/llvm/prebuilt/*/bin)
T=$WORK/apk
rm -rf "$T"; mkdir -p "$T/lib/$ABI" "$T/assets" "$T/classes" "$T/res/drawable" "$(dirname "$APK")"

U=${TRIPLE//-/_}
export "CARGO_TARGET_${U^^}_LINKER=$BIN/$TRIPLE$API-clang" "CC_$U=$BIN/$TRIPLE$API-clang" "AR_$U=$BIN/llvm-ar"
cargo build --release --manifest-path "$REPO/Cargo.toml" --target $TRIPLE -p panocraft-cli
CLI=${CARGO_TARGET_DIR:-$REPO/target}/$TRIPLE/release/panocraft-cli

[ -n "${ORT:-}" ] || { ORT=$WORK/ort-$ABI/libonnxruntime.so; [ -f "$ORT" ] || { mkdir -p "$WORK/ort-$ABI"; curl -fsSL --retry 3 -o "$WORK/ort.aar" https://repo1.maven.org/maven2/com/microsoft/onnxruntime/onnxruntime-android/1.24.3/onnxruntime-android-1.24.3.aar; unzip -oqj "$WORK/ort.aar" "jni/$ABI/libonnxruntime.so" -d "$WORK/ort-$ABI"; }; }

# programs are only unpacked where they can run when named like libraries
L=$T/lib/$ABI
"$BIN/llvm-strip" -o "$L/libpanocraft.so" "$CLI"
for t in "$ENGINE"/hugin/bin/* "$ENGINE"/ffmpeg/bin/*; do cp "$t" "$L/lib$(basename "$t").so"; done
cp "$ORT" "$L/libonnxruntime.so"
cp "$ENGINE/hugin/data/celeste.model" "$T/assets/"
cp "$REPO/src-tauri/icons/128x128@2x.png" "$T/res/drawable/icon.png"

"$BT/aapt2" compile --dir "$T/res" -o "$T/res.zip"
"$BT/aapt2" link -I "$JAR" --manifest "$HERE/AndroidManifest.xml" -A "$T/assets" -o "$T/base.apk" "$T/res.zip"
javac -Xlint:-options -source 11 -target 11 -encoding UTF-8 -classpath "$JAR" -d "$T/classes" "$HERE"/src/app/panocraft/essai/*.java
"$BT/d8" --release --min-api "$API" --lib "$JAR" --output "$T" $(find "$T/classes" -name '*.class')
( cd "$T" && zip -q -9 base.apk classes.dex "lib/$ABI"/* )
"$BT/zipalign" -f -p 4 "$T/base.apk" "$T/aligned.apk"
[ -f "$KEY" ] || keytool -genkeypair -keystore "$KEY" -storepass panocraft -alias essai -keyalg RSA -keysize 2048 -validity 3650 -dname "CN=PanoCraft essai" 2>/dev/null
"$BT/apksigner" sign --ks "$KEY" --ks-pass pass:panocraft --out "$APK" "$T/aligned.apk"
"$BT/apksigner" verify "$APK" && ls -la "$APK"
