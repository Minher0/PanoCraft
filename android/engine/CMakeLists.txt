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

# Keypoints kept from one search to the next (cpfind --cache): written whole,
# where the original rounds them to six digits, so that using them again gives
# what finding them again would. And an image without any (a plain sky) is no
# longer an error when they are read.
file(READ ${H}/hugin_cpfind/localfeatures/KeyPointIO.cpp keys)
function(swap from to)
  string(FIND "${keys}" "${from}" at)
  if(at EQUAL -1)
    message(FATAL_ERROR "KeyPointIO.cpp has changed: ${from}")
  endif()
  string(LENGTH "${from}" n)
  string(SUBSTRING "${keys}" 0 ${at} head)
  math(EXPR at "${at} + ${n}")
  string(SUBSTRING "${keys}" ${at} -1 tail)
  set(keys "${head}${to}${tail}" PARENT_SCOPE)
endfunction()
swap("in && nKeypoints > 0" "in && nKeypoints >= 0")
swap("in >> k->_y >> k->_x >> k->_scale >> k->_ori >> k->_score;" "double at[5]; in.get(); in.read((char*)at, sizeof(at)); k->_y = at[0]; k->_x = at[1]; k->_scale = at[2]; k->_ori = at[3]; k->_score = at[4];")
swap("for (int j = 0; j < dims; j++)
            {
                in >> k->_vec[j];
            }" "in.read((char*)k->_vec, dims * sizeof(double));")
swap("o << y << \" \" << x << \" \" << scale << \" \" << orientation << \" \" << score;
    for (int i = 0; i < dims; i++)
    {
        o << \" \" << vec[i];
    }" "const double at[5] = {y, x, scale, orientation, score}; o.write((const char*)at, sizeof(at)); o.write((const char*)vec, dims * sizeof(double));")
file(CONFIGURE OUTPUT ${GEN}/KeyPointIO.cpp @ONLY CONTENT "${keys}")
set_source_files_properties(${GEN}/KeyPointIO.cpp PROPERTIES INCLUDE_DIRECTORIES ${H}/hugin_cpfind/localfeatures)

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
list(FILTER features EXCLUDE REGEX "(main|KeyPointIO)\\.cpp$")
add_library(localfeatures STATIC ${features} ${GEN}/KeyPointIO.cpp)
target_link_libraries(localfeatures PUBLIC huginbase)

# Android's own memory manager makes threads wait for each other at every large
# block, and matching asks for one at every comparison: `new` goes to mimalloc.
set(MI ${HUGIN}/../mimalloc)
file(CONFIGURE OUTPUT ${GEN}/new.cpp CONTENT "#include <mimalloc-new-delete.h>\n")
add_library(memory OBJECT ${MI}/src/static.c ${GEN}/new.cpp)
target_include_directories(memory PRIVATE ${MI}/include ${MI}/src)
target_compile_definitions(memory PRIVATE MI_STATIC_LIB)

# --- tools ---------------------------------------------------------------------
foreach(t pto_gen cpclean linefind autooptimiser nona verdandi)
  add_executable(${t} ${H}/tools/${t}.cpp)
  target_link_libraries(${t} huginbase)
endforeach()
add_executable(pano_modify ${H}/tools/pano_modify.cpp ${H}/tools/IniParser.cpp ${H}/tools/PanoOptionsFromIni.cpp)
target_link_libraries(pano_modify huginbase)

file(GLOB cpfind ${H}/hugin_cpfind/cpfind/*.cpp)
add_executable(cpfind ${cpfind} $<TARGET_OBJECTS:memory>)
target_link_libraries(cpfind localfeatures celeste flann_cpp)
