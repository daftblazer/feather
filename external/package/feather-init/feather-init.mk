################################################################################
#
# feather-init
#
################################################################################

FEATHER_INIT_VERSION = 0.1
FEATHER_INIT_SITE = $(BR2_EXTERNAL_FEATHER_PATH)/../feather-init
FEATHER_INIT_SITE_METHOD = local
FEATHER_INIT_LICENSE = GPL-3.0-or-later
FEATHER_INIT_DEPENDENCIES = alsa-lib host-pkgconf

# A local source skips Buildroot's download step, where crates are vendored:
# fetch the locked crates into Buildroot's cargo home so the --offline build finds them.
define FEATHER_INIT_FETCH_CRATES
	cd $(@D) && CARGO_HOME=$(BR_CARGO_HOME) $(HOST_DIR)/bin/cargo fetch --locked
endef
FEATHER_INIT_PRE_BUILD_HOOKS += FEATHER_INIT_FETCH_CRATES

define FEATHER_INIT_LINK_INIT
	ln -sf ../usr/bin/feather-init $(TARGET_DIR)/sbin/init
endef
FEATHER_INIT_POST_INSTALL_TARGET_HOOKS += FEATHER_INIT_LINK_INIT

# Keep the build machine's paths out of the binary (panic messages carry source paths).
FEATHER_INIT_CARGO_ENV = \
	RUSTFLAGS="--remap-path-prefix=$(BR_CARGO_HOME)=/cargo --remap-path-prefix=$(@D)=/src"

$(eval $(cargo-package))
