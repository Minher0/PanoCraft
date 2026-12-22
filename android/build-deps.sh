#!/usr/bin/env bash
# Libraries of the PanoCraft engine, compiled for Android with the NDK.
#   WORK=/path/with/src-and-ndk ABI=arm64-v8a android/build-deps.sh
# Everything is static: each tool is then a single file, which runs on a phone
# as well as under qemu-user on the build machine.
set -euo pipefail
WORK=${WORK:-$HOME/android-build}
ABI=${ABI:-arm64-v8a}
API=${API:-28}
NDK=${NDK:-$(ls -d "$WORK"/android-ndk-*/ | tail -1)}
SRC=$WORK/src
OUT=$WORK/$ABI
PREFIX=$OUT/prefix
JOBS=${JOBS:-$(nproc)}
case $ABI in
  arm64-v8a) TRIPLE=aarch64-linux-android ;;
  x86_64) TRIPLE=x86_64-linux-android ;;
  *) echo "ABI inconnue : $ABI" >&2; exit 1 ;;
esac
BIN=$(ls -d "${NDK%/}"/toolchains/llvm/prebuilt/*/bin)
mkdir -p "$OUT/build" "$PREFIX/lib/pkgconfig" "$OUT/log"
export PKG_CONFIG_LIBDIR=$PREFIX/lib/pkgconfig
GEN=(); command -v ninja >/dev/null && GEN=(-G Ninja)

lib() { # name, source folder, cmake options…
  local n=$1 s=$2; shift 2
  [ -f "$OUT/build/$n.ok" ] && return
  echo "== $n"
  { cmake "${GEN[@]}" -S "$s" -B "$OUT/build/$n" \
      -DCMAKE_TOOLCHAIN_FILE="${NDK%/}/build/cmake/android.toolchain.cmake" \
      -DANDROID_ABI="$ABI" -DANDROID_PLATFORM="android-$API" -DANDROID_STL=c++_static \
      -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
      -DCMAKE_INSTALL_PREFIX="$PREFIX" -DCMAKE_FIND_ROOT_PATH="$PREFIX" -DCMAKE_PREFIX_PATH="$PREFIX" "$@" &&
    cmake --build "$OUT/build/$n" -j "$JOBS" && cmake --install "$OUT/build/$n"; } > "$OUT/log/$n.log" 2>&1 ||
    { tail -30 "$OUT/log/$n.log"; echo "ECHEC $n"; exit 1; }
  touch "$OUT/build/$n.ok"
}
conf() { # autotools: name, source folder, configure options…
  local n=$1 s=$2; shift 2
  [ -f "$OUT/build/$n.ok" ] && return
  echo "== $n"
  mkdir -p "$OUT/build/$n"
  ( cd "$OUT/build/$n" &&
    CC="$BIN/$TRIPLE$API-clang" CXX="$BIN/$TRIPLE$API-clang++" AR="$BIN/llvm-ar" RANLIB="$BIN/llvm-ranlib" STRIP="$BIN/llvm-strip" \
    CFLAGS="-O2 -fPIC" "$s/configure" --host="$TRIPLE" --prefix="$PREFIX" --disable-shared --enable-static "$@" &&
    make -j "$JOBS" ${MAKEARGS:-} && make install ${MAKEARGS:-} ) > "$OUT/log/$n.log" 2>&1 ||
    { tail -30 "$OUT/log/$n.log"; echo "ECHEC $n"; exit 1; }
  touch "$OUT/build/$n.ok"
}

lib jpeg "$SRC/jpeg" -DENABLE_SHARED=OFF -DWITH_TURBOJPEG=OFF
lib png "$SRC/png" -DPNG_SHARED=OFF -DPNG_TESTS=OFF -DPNG_TOOLS=OFF
lib tiff "$SRC/tiff" -Dtiff-tools=OFF -Dtiff-tests=OFF -Dtiff-contrib=OFF -Dtiff-docs=OFF -Dlzma=OFF -Dzstd=OFF -Dwebp=OFF -Djbig=OFF -Dlerc=OFF -Dlibdeflate=OFF -Dcxx=OFF
# (recent versions of CMake prefer this file, which wants a module of its own)
rm -rf "$PREFIX/lib/cmake/tiff"
lib expat "$SRC/expat/expat" -DEXPAT_BUILD_TOOLS=OFF -DEXPAT_BUILD_EXAMPLES=OFF -DEXPAT_BUILD_TESTS=OFF -DEXPAT_SHARED_LIBS=OFF
lib exiv2 "$SRC/exiv2" -DEXIV2_BUILD_SAMPLES=OFF -DEXIV2_BUILD_EXIV2_COMMAND=OFF -DEXIV2_ENABLE_XMP=ON -DEXIV2_ENABLE_BROTLI=OFF -DEXIV2_ENABLE_INIH=OFF -DEXIV2_ENABLE_NLS=OFF -DEXIV2_ENABLE_BMFF=OFF
lib fftw "$SRC/fftw" -DBUILD_TESTS=OFF $([ "$ABI" = arm64-v8a ] || echo -DENABLE_SSE2=ON)
# (its source archive target wants the documentation, which is not built)
sed -i 's/^\( *\)ADD_DEPENDENCIES(PACKAGE_SRC_TAR doc_cpp)/\1#&/' "$SRC/vigra/CMakeLists.txt"
lib vigra "$SRC/vigra" -DWITH_VIGRANUMPY=OFF -DWITH_HDF5=OFF -DWITH_OPENEXR=OFF -DWITH_LEMON=OFF -DWITH_BOOST_GRAPH=OFF -DWITH_BOOST_THREAD=OFF -DVIGRA_STATIC_LIB=ON -DBUILD_TESTS=OFF -DBUILD_DOCS=OFF -DTEST_VIGRANUMPY=OFF -DAUTOBUILD_TESTS=OFF
conf lcms2 "$SRC/lcms2" --without-jpeg --without-tiff
# (the documentation is not in the archive)
sed -i '/^SUBDIRS = /s/ doc\b//' "$SRC/gsl/Makefile.in"
conf gsl "$SRC/gsl"
lib pano13 "$SRC/pano13" -DSUPPORT_JAVA_PROGRAMS=OFF
if [ ! -f "$OUT/build/sqlite.ok" ]; then
  echo "== sqlite"
  f=$(find "$SRC/sqlite" -name sqlite3.c | head -1)
  if [ -z "$f" ]; then ( cd "$SRC/sqlite" && ./configure >/dev/null && make sqlite3.c >/dev/null 2>&1 ); f=$SRC/sqlite/sqlite3.c; fi
  "$BIN/$TRIPLE$API-clang" -O2 -fPIC -DSQLITE_OMIT_LOAD_EXTENSION -c "$f" -o "$OUT/build/sqlite3.o"
  "$BIN/llvm-ar" rcs "$PREFIX/lib/libsqlite3.a" "$OUT/build/sqlite3.o"
  cp "$(dirname "$f")/sqlite3.h" "$PREFIX/include/"
  touch "$OUT/build/sqlite.ok"
fi
# (headers only)
if [ ! -d "$PREFIX/include/boost" ]; then
  mkdir -p "$PREFIX/include/boost"
  for d in "$SRC"/boost/libs/*/include/boost "$SRC"/boost/libs/*/*/include/boost; do [ -d "$d" ] && cp -r "$d/." "$PREFIX/include/boost/"; done
fi
ls "$PREFIX/lib"/*.a
