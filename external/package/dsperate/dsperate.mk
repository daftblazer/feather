################################################################################
#
# dsperate
#
################################################################################

# DSperate's emulator core as a shared library with a plain C interface (feather-ds/ in this
# repository), built inside DSperate's CMake so it gets the core's flags, LTO and PGO profile.
# feather-play loads it at run time; DSperate's own SDL frontend is not built.
DSPERATE_VERSION = 2353f8a84c157d6daf26a50629d10f2cc8cd04b0
DSPERATE_SITE = $(call github,beebono,DSperate,$(DSPERATE_VERSION))
DSPERATE_LICENSE = GPL-3.0-or-later
DSPERATE_LICENSE_FILES = LICENSE
# vulkan-headers: the core's GPU paths include them; nothing Vulkan is on the target.
DSPERATE_DEPENDENCIES = vulkan-headers

DSPERATE_CONF_OPTS = \
	-C $(DSPERATE_PKGDIR)/dsperate.cmake \
	-DCMAKE_BUILD_TYPE=Release \
	-DDSPERATE_TESTS=OFF \
	-DDSPERATE_HEADLESS=OFF \
	-DDSPERATE_SDL=OFF \
	-DDSPERATE_WAYLAND=OFF \
	-DDSPERATE_NET=OFF \
	-DDSPERATE_CHEEVOS=OFF \
	-DDSPERATE_PGO=use \
	-DDSPERATE_EXTRA_FRONTEND=$(BR2_EXTERNAL_FEATHER_PATH)/../feather-ds

# feather-ds/ is Feather's own source outside the pinned download: after changing it, run
# `make BOARD=rg-ds dsperate-rebuild`.

# The profile must match the compiler and flags, or the build would silently be an unprofiled one.
define DSPERATE_CHECK_PGO
	grep -qx "fingerprint $$(cat $(DSPERATE_BUILDDIR)/pgo-fingerprint)" \
		$(@D)/pgo/aarch64-gcc15.1.0/MANIFEST || \
		{ echo "dsperate: PGO profile does not match this toolchain/flags"; exit 1; }
endef
DSPERATE_POST_CONFIGURE_HOOKS += DSPERATE_CHECK_PGO

define DSPERATE_INSTALL_TARGET_CMDS
	$(INSTALL) -D -m 0755 $(DSPERATE_BUILDDIR)/extra_frontend/libfeather-dscore.so $(TARGET_DIR)/usr/lib/feather/libfeather-dscore.so
endef

$(eval $(cmake-package))
