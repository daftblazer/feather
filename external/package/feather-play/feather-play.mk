################################################################################
#
# feather-play
#
################################################################################

FEATHER_PLAY_VERSION = 0.1
FEATHER_PLAY_SITE = $(BR2_EXTERNAL_FEATHER_PATH)/../feather-play
FEATHER_PLAY_SITE_METHOD = local
FEATHER_PLAY_LICENSE = MIT
FEATHER_PLAY_DEPENDENCIES = alsa-lib host-pkgconf

# A local source skips Buildroot's download step, where crates are vendored:
# fetch the locked crates into Buildroot's cargo home so the --offline build finds them.
define FEATHER_PLAY_FETCH_CRATES
	cd $(@D) && CARGO_HOME=$(BR_CARGO_HOME) $(HOST_DIR)/bin/cargo fetch --locked
endef
FEATHER_PLAY_PRE_BUILD_HOOKS += FEATHER_PLAY_FETCH_CRATES

$(eval $(cargo-package))
