################################################################################
#
# dsperate
#
################################################################################

DSPERATE_VERSION = 2353f8a84c157d6daf26a50629d10f2cc8cd04b0
DSPERATE_SITE = $(call github,beebono,DSperate,$(DSPERATE_VERSION))
DSPERATE_LICENSE = GPL-3.0-or-later
DSPERATE_LICENSE_FILES = LICENSE
DSPERATE_DEPENDENCIES = sdl2 alsa-lib vulkan-headers

# GPU, Vulkan and ALSA capture are opened at run time; SDL2 is the only library linked.
# No network or RetroAchievements code in a Feather build, and no test or headless binaries.
DSPERATE_CONF_OPTS = \
	-C $(DSPERATE_PKGDIR)/dsperate.cmake \
	-DCMAKE_BUILD_TYPE=Release \
	-DDSPERATE_TESTS=OFF \
	-DDSPERATE_HEADLESS=OFF \
	-DDSPERATE_WAYLAND=OFF \
	-DDSPERATE_NET=OFF \
	-DDSPERATE_CHEEVOS=OFF \
	-DDSPERATE_PGO=use

# The profile must match the compiler and flags, or the build would silently be an unprofiled one.
define DSPERATE_CHECK_PGO
	grep -qx "fingerprint $$(cat $(DSPERATE_BUILDDIR)/pgo-fingerprint)" \
		$(@D)/pgo/aarch64-gcc15.1.0/MANIFEST || \
		{ echo "dsperate: PGO profile does not match this toolchain/flags"; exit 1; }
endef
DSPERATE_POST_CONFIGURE_HOOKS += DSPERATE_CHECK_PGO

# No install rules upstream: the one binary, and Feather's read-only configuration.
define DSPERATE_INSTALL_TARGET_CMDS
	$(INSTALL) -D -m 0755 $(DSPERATE_BUILDDIR)/src/frontend/sdl/dsperate $(TARGET_DIR)/usr/bin/dsperate
	$(INSTALL) -D -m 0644 $(DSPERATE_PKGDIR)/dsperate.ini $(TARGET_DIR)/etc/dsperate/dsperate.ini
endef

$(eval $(cmake-package))
