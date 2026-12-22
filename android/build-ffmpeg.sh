#!/usr/bin/env bash
# ffmpeg for Android, reduced to reading videos: PanoCraft only extracts
# pictures (grey frames on a pipe, JPEG files). No network, no encoder of video.
set -euo pipefail
WORK=${WORK:-$HOME/android-build}
ABI=${ABI:-arm64-v8a}
API=${API:-28}
NDK=${NDK:-$(ls -d "$WORK"/android-ndk-*/ | tail -1)}
BIN=$(ls -d "${NDK%/}"/toolchains/llvm/prebuilt/*/bin)
OUT=$WORK/$ABI
case $ABI in
  arm64-v8a) T=aarch64-linux-android; ARCH=(--arch=aarch64) ;;
  x86_64) T=x86_64-linux-android; ARCH=(--arch=x86_64 --disable-x86asm) ;;
esac
mkdir -p "$OUT/build/ffmpeg" "$OUT/log"
cd "$OUT/build/ffmpeg"
[ -f ffbuild/config.mak ] || "$WORK/src/ffmpeg/configure" --target-os=android "${ARCH[@]}" --enable-cross-compile \
  --cc="$BIN/$T$API-clang" --cxx="$BIN/$T$API-clang++" --ar="$BIN/llvm-ar" --nm="$BIN/llvm-nm" --ranlib="$BIN/llvm-ranlib" --strip="$BIN/llvm-strip" \
  --enable-gpl --enable-version3 --enable-static --disable-shared --extra-ldexeflags=-static \
  --disable-autodetect --enable-zlib --disable-network --disable-doc --disable-debug --disable-ffplay --disable-ffprobe --disable-avdevice \
  --disable-encoders --enable-encoder=mjpeg,rawvideo,png,mpeg4 --disable-muxers --enable-muxer=image2,rawvideo,mp4,null \
  > "$OUT/log/ffmpeg.log" 2>&1 || { tail -20 "$OUT/log/ffmpeg.log"; exit 1; }
make -j "${JOBS:-$(nproc)}" ffmpeg >> "$OUT/log/ffmpeg.log" 2>&1 || { grep -E "error|undefined" "$OUT/log/ffmpeg.log" | tail; exit 1; }
ls -la ffmpeg
