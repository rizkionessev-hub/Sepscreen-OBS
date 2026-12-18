cmake_minimum_required(VERSION 3.20)
project(sepscreen LANGUAGES C)

# Diisi oleh CI / perintah build manual (lihat README):
#   OBS_SRC      folder obs-studio (cukup libobs/ dan deps/w32-pthreads/ untuk header)
#   OBS_LIB      obs.lib (Windows) atau libobs.so
#   CORE_LIB     sepscreen_core.lib / libsepscreen_core.a hasil `cargo build --release` di core/
#   CORE_SYSLIBS daftar library sistem dari `cargo rustc ... --print native-static-libs` (dipisah ;)
set(OBS_SRC "" CACHE PATH "obs-studio source")
set(OBS_LIB "" CACHE FILEPATH "libobs")
set(CORE_LIB "" CACHE FILEPATH "sepscreen core static lib")
set(CORE_SYSLIBS "" CACHE STRING "system libs needed by the Rust core")

add_library(sepscreen MODULE plugin/sepscreen-source.c)
set_target_properties(sepscreen PROPERTIES PREFIX "" C_STANDARD 11)
target_include_directories(sepscreen PRIVATE plugin ${OBS_SRC}/libobs)
if(WIN32)
  target_include_directories(sepscreen PRIVATE ${OBS_SRC}/deps/w32-pthreads)
endif()
target_link_libraries(sepscreen PRIVATE ${CORE_LIB} ${OBS_LIB} ${CORE_SYSLIBS})
