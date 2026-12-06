# SPDX-License-Identifier: GPL-3.0-or-later
# feather-ds: Feather's Nintendo DS player, a small frontend over DSperate's core library.
#
# Not a standalone project: DSperate's top-level CMake adds this directory (cache variable
# DSPERATE_EXTRA_FRONTEND, a patch Feather carries), so the player is built with the same flags,
# LTO and PGO profile as the core. It links dsperate_core only: no SDL, no GL, no Mesa.
#
# Build (host, with the unit tests):
#   cmake -S <dsperate> -B <build> -G Ninja -DDSPERATE_SDL=OFF -DDSPERATE_HEADLESS=OFF \
#         -DDSPERATE_NET=OFF -DDSPERATE_CHEEVOS=OFF -DDSPERATE_TESTS=OFF \
#         -DDSPERATE_EXTRA_FRONTEND=<feather>/feather-ds
#   cmake --build <build> && ctest --test-dir <build>/extra_frontend

find_package(Threads REQUIRED)
find_package(ALSA REQUIRED)

enable_testing()

add_library(feather_ds_lib STATIC
  src/audio.cpp
  src/audio_ring.cpp
  src/backlight.cpp
  src/start_blank.cpp
  src/input.cpp
  src/kms.cpp
  src/panel_pick.cpp
  src/panel_scale.cpp
  src/save.cpp
  src/timing.cpp)
target_link_libraries(feather_ds_lib PUBLIC dsperate_core Threads::Threads ALSA::ALSA)
# DSperate's frontend headers (rt_budget.h, drm_uapi.h, ...) are included by their path under src/.
target_include_directories(feather_ds_lib PUBLIC ${CMAKE_CURRENT_SOURCE_DIR}/src)

add_executable(feather-ds src/main.cpp)
target_link_libraries(feather-ds PRIVATE feather_ds_lib)

foreach(t scale input panel_pick audio_ring save start_blank)
  add_executable(test_${t} tests/${t}_test.cpp)
  target_link_libraries(test_${t} PRIVATE feather_ds_lib)
  add_test(NAME ${t} COMMAND test_${t})
endforeach()
