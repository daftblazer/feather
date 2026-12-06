# SPDX-License-Identifier: GPL-3.0-or-later
# feather-ds: DSperate's DS core as a shared library, libfeather-dscore.so, with the plain C
# interface of src/fds.h. feather-play (Rust) loads it at run time and owns the display, sound,
# input and saves.
#
# Not a standalone project: DSperate's top-level CMake adds this directory (cache variable
# DSPERATE_EXTRA_FRONTEND, a patch Feather carries), so the library is built with the same flags,
# LTO and PGO profile as the core. It links dsperate_core only: no SDL, no GL, no Mesa, no ALSA.
# The core's objects stay non-PIC (as they were in the player's executable): the version script
# makes every symbol but fds_* local, so the link is whole-program LTO like an executable's.
#
# Build (host):
#   cmake -S <dsperate> -B <build> -G Ninja -DCMAKE_BUILD_TYPE=Release -DDSPERATE_SDL=OFF \
#         -DDSPERATE_HEADLESS=OFF -DDSPERATE_NET=OFF -DDSPERATE_CHEEVOS=OFF -DDSPERATE_TESTS=OFF \
#         -DDSPERATE_PGO=OFF -DDSPERATE_EXTRA_FRONTEND=<feather>/feather-ds
#   cmake --build <build>      # <build>/extra_frontend/libfeather-dscore.so

add_library(feather-dscore SHARED src/fds.cpp src/timing.cpp)
target_link_libraries(feather-dscore PRIVATE dsperate_core)
# DSperate's frontend headers (rt_budget.h, rom_ahead.h, ...) are included by their path under src/.
target_include_directories(feather-dscore PRIVATE ${CMAKE_CURRENT_SOURCE_DIR}/src)
target_link_options(feather-dscore PRIVATE
  -Wl,--version-script=${CMAKE_CURRENT_SOURCE_DIR}/fds.map
  -Wl,--exclude-libs,ALL
  -Wl,-z,now)
set_target_properties(feather-dscore PROPERTIES LINK_DEPENDS ${CMAKE_CURRENT_SOURCE_DIR}/fds.map)
