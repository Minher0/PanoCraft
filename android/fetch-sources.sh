#!/usr/bin/env bash
# Sources of the engine for Android, and the NDK, checked against known sums.
#   WORK=/path android/fetch-sources.sh
set -euo pipefail
WORK=${WORK:-$HOME/android-build}
mkdir -p "$WORK/dl" "$WORK/src"
cd "$WORK"
D=https://deb.debian.org/debian/pool/main
get() { # name, sum, url
  local f="dl/$1"
  [ -f "$f" ] && echo "$2  $f" | sha256sum -c --quiet 2>/dev/null || {
    curl -fsSL --retry 4 -o "$f" "$3"
    echo "$2  $f" | sha256sum -c --quiet
  }
  case $1 in
    *.zip) ls -d android-ndk-*/ >/dev/null 2>&1 || unzip -q "$f" ;;
    *) local n=${1%%.tar*}; [ -d "src/$n" ] || { mkdir -p "src/$n.part"; tar xf "$f" -C "src/$n.part" --strip-components=1; mv "src/$n.part" "src/$n"; } ;;
  esac
  echo "$1"
}
get boost.tar.xz 404df4b4072fc7f2d4483d4fc2d61ff6f554dd80c9a812652684d5952e881c91 "$D/b/boost1.83/boost1.83_1.83.0.orig.tar.xz"
get enblend.tar.gz 8703e324939ebd70d76afd350e56800f5ea2c053a040a5f5218b2a1a4300bd48 "$D/e/enblend-enfuse/enblend-enfuse_4.2.orig.tar.gz"
get exiv2.tar.xz ea66f50bb57d3ee9a38ccf65c8cd8af52b69e8bb0ee8448f314dce8a7c27f0db "$D/e/exiv2/exiv2_0.28.5+dfsg.orig.tar.xz"
get expat.tar.gz 6e8ce7b52ebbaa423c59becc7cf1e6875c42e49228c062ac8123c10e700cec27 "$D/e/expat/expat_2.9.0.orig.tar.gz"
get ffmpeg.tar.xz 05ee0b03119b45c0bdb4df654b96802e909e0a752f72e4fe3794f487229e5a41 "https://ffmpeg.org/releases/ffmpeg-8.0.1.tar.xz"
get fftw.tar.gz 56c932549852cddcfafdab3820b0200c7742675be92179e59e6215b340e26467 "$D/f/fftw3/fftw3_3.3.10.orig.tar.gz"
get gsl.tar.gz 69614b7005133a2d3a75827044164de98670568382e3192888a3185578451a70 "$D/g/gsl/gsl_2.8+dfsg.orig.tar.gz"
get hugin.tar.bz2 7cf8eb33a6a8848cc7f816faf4bc88389228883d5513136dccb5cb243912ab79 "https://downloads.sourceforge.net/project/hugin/hugin/hugin-2025.0/hugin-2025.0.1.tar.bz2"
get jpeg.tar.gz 3a13a5ba767dc8264bc40b185e41368a80d5d5f945944d1dbaa4b2fb0099f4e5 "$D/libj/libjpeg-turbo/libjpeg-turbo_3.1.3.orig.tar.gz"
get lcms2.tar.gz d873d34ad8b9b4cea010631f1a6228d2087475e4dc5e763eb81acc23d9d45a51 "$D/l/lcms2/lcms2_2.16.orig.tar.gz"
get mimalloc.tar.xz 9f8a5c6d00f5dc5cd288079c1b86bbdf307f7b826f1ac06c63d283644364f0aa "$D/m/mimalloc/mimalloc_3.7.2+ds.orig.tar.xz"
get ndk.zip dfb20d396df28ca02a8c708314b814a4d961dc9074f9a161932746f815aa552f "https://dl.google.com/android/repository/android-ndk-r28c-linux.zip"
get pano13.tar.xz 07a0ae6755ba0fc2053ea9937a42ff802524f1c30953d5922ddcab5e3f53681c "$D/libp/libpano13/libpano13_2.9.23+dfsg.orig.tar.xz"
get png.tar.gz a9d4df463d36a6e5f9c29bd6f4967312d17e996c1854f3511f833924eb1993cf "$D/libp/libpng1.6/libpng1.6_1.6.58.orig.tar.gz"
get sqlite.tar.xz faeff7682200b3dd58c8f0f229892a7271c73c1fdabc86e7315eb31eb7cb6e83 "$D/s/sqlite3/sqlite3_3.54.1.orig.tar.xz"
get tiff.tar.bz2 2b8b5c4e79cb2a4651796602e45d6179b7f18bc283feab417b8e881ef7e81862 "$D/t/tiff/tiff_4.7.0.orig.tar.bz2"
get vigra.tar.xz aa6f2ff404668ee95bdecfca14f7d3d37ad2d329432f8d3138520e132428bb48 "$D/libv/libvigraimpex/libvigraimpex_1.12.2+dfsg.orig.tar.xz"
