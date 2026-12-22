#!/usr/bin/env bash
# Hugin's tools and enblend for Android, after build-deps.sh.
set -euo pipefail
WORK=${WORK:-$HOME/android-build}
ABI=${ABI:-arm64-v8a}
API=${API:-28}
NDK=${NDK:-$(ls -d "$WORK"/android-ndk-*/ | tail -1)}
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=$WORK/$ABI
cmake -G Ninja -S "$HERE/engine" -B "$OUT/build/engine" \
  -DCMAKE_TOOLCHAIN_FILE="${NDK%/}/build/cmake/android.toolchain.cmake" -DANDROID_ABI="$ABI" -DANDROID_PLATFORM="android-$API" \
  -DANDROID_STL=c++_static -DCMAKE_BUILD_TYPE=Release -DCMAKE_C_FLAGS_RELEASE="-O3 -DNDEBUG" -DCMAKE_CXX_FLAGS_RELEASE="-O3 -DNDEBUG" \
  -DHUGIN="$WORK/src/hugin" -DLIBS="$OUT/prefix" > "$OUT/log/engine.log"
cmake --build "$OUT/build/engine" -j "${JOBS:-$(nproc)}" -- ${KEEP:+-k 0} "$@"

# enblend has its own build system
if [ ! -f "$OUT/build/enblend.ok" ]; then
  BIN=$(ls -d "${NDK%/}"/toolchains/llvm/prebuilt/*/bin)
  case $ABI in arm64-v8a) T=aarch64-linux-android ;; x86_64) T=x86_64-linux-android ;; esac
  grep -q '<limits>' "$WORK/src/enblend/src/minimizer.cc" || sed -i 's/^#include <gsl\/gsl_errno.h>/#include <limits>\n&/' "$WORK/src/enblend/src/minimizer.cc"
  # three independent computations run together (same pixels, a fifth less time)
  grep -q 'PanoCraft: the three pyramids' "$WORK/src/enblend/src/enblend.h" || patch -d "$WORK/src/enblend" -p1 < "$HERE/engine/enblend-pyramids.patch"
  mkdir -p "$OUT/build/enblend"
  # configure insists on LaTeX, for a documentation that is not built
  mkdir -p "$OUT/build/no-latex"; for t in latex pdflatex; do printf '#!/bin/sh\n' > "$OUT/build/no-latex/$t"; chmod +x "$OUT/build/no-latex/$t"; done
  ( cd "$OUT/build/enblend" && export PATH="$PATH:$OUT/build/no-latex" &&
    CC="$BIN/$T$API-clang" CXX="$BIN/$T$API-clang++" AR="$BIN/llvm-ar" RANLIB="$BIN/llvm-ranlib" \
    CPPFLAGS="-I$OUT/prefix/include" CFLAGS="-O3" CXXFLAGS="-O3 -std=gnu++14 -DVIGRA_STATIC_LIB" \
    LDFLAGS="-L$OUT/prefix/lib -static -fopenmp -static-openmp" LIBS="-lvigraimpex -ltiff -ljpeg -lpng -llcms2 -lgsl -lgslcblas -lz -lm" \
    "$WORK/src/enblend/configure" --host="$T" --enable-openmp --with-openexr=no --without-tcmalloc --disable-opencl --with-boost="$OUT/prefix" --with-boost-filesystem=no &&
    make -C src signature.h && for d in layer_selection dynamic_loader; do make -j "${JOBS:-$(nproc)}" -C src/$d || exit 1; done && make -j "${JOBS:-$(nproc)}" -C src enblend ) > "$OUT/log/enblend.log" 2>&1 || { grep -E "error|undefined" "$OUT/log/enblend.log" | head -20; tail -5 "$OUT/log/enblend.log"; echo "ECHEC enblend"; exit 1; }
  touch "$OUT/build/enblend.ok"
fi
