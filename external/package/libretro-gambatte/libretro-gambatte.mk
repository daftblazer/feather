################################################################################
#
# libretro-gambatte
#
################################################################################

LIBRETRO_GAMBATTE_VERSION = b14881d382d251c75dcf465ccc9e0f1e1bb39ca9
LIBRETRO_GAMBATTE_SITE = $(call github,libretro,gambatte-libretro,$(LIBRETRO_GAMBATTE_VERSION))
LIBRETRO_GAMBATTE_LICENSE = GPL-2.0
LIBRETRO_GAMBATTE_LICENSE_FILES = COPYING

# The flags go in through the environment, not the make command line: the makefile appends its
# include paths to them, which a command-line value would override. It also asks the VCS for a
# version string (tarballs have none) and links in a network layer the device has no use for.
define LIBRETRO_GAMBATTE_BUILD_CMDS
	$(TARGET_MAKE_ENV) \
		CC="$(TARGET_CC)" CXX="$(TARGET_CXX)" AR="$(TARGET_AR)" \
		CFLAGS="$(TARGET_CFLAGS) -O2 -mcpu=cortex-a55" \
		CXXFLAGS="$(TARGET_CXXFLAGS) -O2 -mcpu=cortex-a55" \
		LDFLAGS="$(TARGET_LDFLAGS)" \
		$(MAKE) -C $(@D) -f Makefile.libretro platform=unix HAVE_NETWORK=0
endef

define LIBRETRO_GAMBATTE_INSTALL_TARGET_CMDS
	$(INSTALL) -D -m 0755 $(@D)/gambatte_libretro.so \
		$(TARGET_DIR)/usr/lib/libretro/gambatte_libretro.so
endef

$(eval $(generic-package))
