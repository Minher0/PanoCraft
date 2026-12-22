# The tools of Hugin that PanoCraft runs, and nothing else: no
# window toolkit, no OpenGL (PanoCraft never asks for it). The sources that
# compute are the original ones; only two spots tied to the desktop change,
# see patches below.
cmake_minimum_required(VERSION 3.22)
project(panocraft-engine C CXX)
set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(HUGIN "" CACHE PATH "Sources of Hugin 2025.0.1")
set(LIBS "" CACHE PATH "Where build-deps.sh installed the libraries")
set(H ${HUGIN}/src)
set(GEN ${CMAKE_BINARY_DIR}/generated)

find_package(OpenMP REQUIRED)
add_compile_options(${OpenMP_CXX_FLAGS})
add_link_options(${OpenMP_CXX_FLAGS} -static-openmp -static)
add_compile_definitions(HUGIN_ANDROID VIGRA_STATIC_LIB _FLANN_VERSION=1.7.1 FLANN_STATIC)

# --- configuration headers ------------------------------------------------
set(V_MAJOR 2025)
set(V_MINOR 0)
set(V_PATCH 1)
set(HUGIN_WC_REVISION 0)
set(HUGIN_PACKAGE_VERSION 2025.0.1)
set(DISPLAY_VERSION 2025.0.1)
set(HAVE_LOG1P 1)
set(HAVE_OPENMP 1)
set(HAVE_FFTW 1)
configure_file(${H}/hugin_config.h.in.cmake ${GEN}/hugin_config.h)
configure_file(${H}/hugin_version.h.in.cmake ${GEN}/hugin_version.h)

# --- patches ---------------------------------------------------------------
# OpenGL: opening a context is refused, and data files are looked for where
# the application puts them.
file(READ ${H}/hugin_base/hugin_utils/utils.cpp utils)
string(REPLACE "#include <GL/glew.h>" "" utils "${utils}")
string(REPLACE "return std::string(INSTALL_DATA_DIR);" "const char* dir = getenv(\"HUGIN_DATA\"); return dir ? std::string(dir) + \"/\" : std::string();" utils "${utils}")
string(FIND "${utils}" "// initialization and wrapup of GPU for GPU remapping" from)
string(FIND "${utils}" "\nbool wrapupGPU()" to)
if(from EQUAL -1 OR to EQUAL -1)
  message(FATAL_ERROR "utils.cpp has changed")
endif()
string(SUBSTRING "${utils}" 0 ${from} head)
string(SUBSTRING "${utils}" ${to} -1 tail)
file(CONFIGURE OUTPUT ${GEN}/utils.cpp @ONLY CONTENT "${head}static void DestroyContext() {}\nbool initGPU(int*, char**) { return false; }\n${tail}")
set_source_files_properties(${GEN}/utils.cpp PROPERTIES INCLUDE_DIRECTORIES ${H}/hugin_base/hugin_utils)

# --- libraries ---------------------------------------------------------------
include_directories(BEFORE ${GEN} ${H}/hugin_base ${H} ${H}/celeste ${H}/hugin_cpfind ${H}/foreign ${LIBS}/include)
foreach(l vigraimpex tiff jpeg png lcms2 exiv2 expat pano13 sqlite3 gsl gslcblas fftw3)
  add_library(${l} STATIC IMPORTED)
  set_target_properties(${l} PROPERTIES IMPORTED_LOCATION ${LIBS}/lib/lib${l}.a)
endforeach()
set(images vigraimpex tiff jpeg png lcms2 z m dl)

add_library(levmar STATIC ${H}/foreign/levmar/lm.c ${H}/foreign/levmar/Axb.c ${H}/foreign/levmar/misc.c)
add_library(flann_cpp STATIC ${H}/foreign/flann/flann_cpp.cpp)

file(GLOB_RECURSE base ${H}/hugin_base/*.cpp)
list(FILTER base EXCLUDE REGEX "(hugin_utils/utils|vigra_ext/ImageTransformsGPU)\\.cpp$")
add_library(huginbase STATIC ${base} ${GEN}/utils.cpp ${CMAKE_CURRENT_SOURCE_DIR}/no_gpu.cpp)
target_link_libraries(huginbase PUBLIC levmar exiv2 expat pano13 sqlite3 fftw3 ${images})

file(GLOB celeste ${H}/celeste/*.cpp)
list(FILTER celeste EXCLUDE REGEX "/Main\\.cpp$")
add_library(celeste STATIC ${celeste})
target_link_libraries(celeste PUBLIC huginbase)

file(GLOB features ${H}/hugin_cpfind/localfeatures/*.cpp)
list(FILTER features EXCLUDE REGEX "main\\.cpp$")
add_library(localfeatures STATIC ${features})
target_link_libraries(localfeatures PUBLIC huginbase)

# --- tools ---------------------------------------------------------------------
foreach(t pto_gen cpclean linefind autooptimiser nona verdandi)
  add_executable(${t} ${H}/tools/${t}.cpp)
  target_link_libraries(${t} huginbase)
endforeach()
add_executable(pano_modify ${H}/tools/pano_modify.cpp ${H}/tools/IniParser.cpp ${H}/tools/PanoOptionsFromIni.cpp)
target_link_libraries(pano_modify huginbase)

file(GLOB cpfind ${H}/hugin_cpfind/cpfind/*.cpp)
add_executable(cpfind ${cpfind})
target_link_libraries(cpfind localfeatures celeste flann_cpp)
