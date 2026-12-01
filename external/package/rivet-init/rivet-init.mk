################################################################################
#
# rivet-init
#
################################################################################

RIVET_INIT_VERSION = 0.1
RIVET_INIT_SITE = $(BR2_EXTERNAL_RIVET_PATH)/../rivet-init
RIVET_INIT_SITE_METHOD = local
RIVET_INIT_LICENSE = MIT
RIVET_INIT_DEPENDENCIES = alsa-lib host-pkgconf

# A local source skips Buildroot's download step, where crates are vendored:
# fetch the locked crates into Buildroot's cargo home so the --offline build finds them.
define RIVET_INIT_FETCH_CRATES
	cd $(@D) && CARGO_HOME=$(BR_CARGO_HOME) $(HOST_DIR)/bin/cargo fetch --locked
endef
RIVET_INIT_PRE_BUILD_HOOKS += RIVET_INIT_FETCH_CRATES

define RIVET_INIT_LINK_INIT
	ln -sf ../usr/bin/rivet-init $(TARGET_DIR)/sbin/init
endef
RIVET_INIT_POST_INSTALL_TARGET_HOOKS += RIVET_INIT_LINK_INIT

$(eval $(cargo-package))
