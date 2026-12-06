# DSperate's compile settings, preloaded with cmake -C. The PGO profile DSperate ships for
# Buildroot's GCC 15.1 (pgo/aarch64-gcc15.1.0) is fingerprinted against exactly these and the
# toolchain's own flags (Bootlin aarch64 glibc bleeding-edge 2025.08-1, cortex-a55, Buildroot's
# default hardening): change any of them only together with a fresh profile.
set(CMAKE_C_FLAGS_RELEASE "-O3 -DNDEBUG" CACHE STRING "")
set(CMAKE_CXX_FLAGS_RELEASE "-O3 -DNDEBUG" CACHE STRING "")
set(DSPERATE_TUNE "-mcpu=cortex-a55" CACHE STRING "")
