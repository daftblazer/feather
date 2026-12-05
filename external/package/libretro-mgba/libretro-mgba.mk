################################################################################
#
# libretro-mgba
#
################################################################################

LIBRETRO_MGBA_VERSION = 1cf9aba08f86ce07e855cb255bfc254c56e24cd8
LIBRETRO_MGBA_SITE = $(call github,libretro,mgba,$(LIBRETRO_MGBA_VERSION))
LIBRETRO_MGBA_LICENSE = MPL-2.0
LIBRETRO_MGBA_LICENSE_FILES = LICENSE

# This revision has no Makefile.libretro: the core comes out of the CMake build
# (BUILD_LIBRETRO), with the frontends and every optional library switched off.
LIBRETRO_MGBA_CONF_OPTS = \
	-DBUILD_LIBRETRO=ON -DSKIP_LIBRARY=ON \
	-DLIBRETRO_LIBDIR=/usr/lib/libretro \
	-DBUILD_QT=OFF -DBUILD_SDL=OFF -DBUILD_GL=OFF -DBUILD_GLES2=OFF -DBUILD_GLES3=OFF \
	-DUSE_EPOXY=OFF -DENABLE_DEBUGGERS=OFF -DENABLE_GDB_STUB=OFF -DUSE_MINIZIP=OFF -DUSE_EDITLINE=OFF \
	-DUSE_ELF=OFF -DUSE_LUA=OFF -DUSE_JSON_C=OFF -DUSE_FREETYPE=OFF -DUSE_LZMA=OFF \
	-DUSE_DISCORD_RPC=OFF -DENABLE_SCRIPTING=OFF -DDISABLE_DEPS=ON \
	-DUSE_ZLIB=OFF -DUSE_LIBZIP=OFF -DUSE_PNG=OFF -DUSE_SQLITE3=OFF -DUSE_FFMPEG=OFF \
	-DCMAKE_C_FLAGS="$(TARGET_CFLAGS) -O2 -mcpu=cortex-a55"

$(eval $(cmake-package))
