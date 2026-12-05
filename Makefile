# Feather: thin wrapper around Buildroot with the Feather external tree.
# Output goes to $(FEATHER_OUT) (default build/<board>), downloads to $(FEATHER_DL).
BOARD     ?= rg353vs
FEATHER_OUT ?= $(CURDIR)/build/$(BOARD)
FEATHER_DL  ?= $(CURDIR)/dl
# Boot ROM dumps (gb_bios.bin, gbc_bios.bin, gba_bios.bin) copied into the FEATHER partition by post-image.sh;
# unset means no boot ROMs.
export FEATHER_BIOS_DIR
# The kernel stores who built it in its version string: keep the builder's names out of images.
export KBUILD_BUILD_USER = feather
export KBUILD_BUILD_HOST = feather

BR = $(MAKE) -C buildroot O=$(FEATHER_OUT) BR2_EXTERNAL=$(CURDIR)/external BR2_DL_DIR=$(FEATHER_DL)

all: $(FEATHER_OUT)/.config
	$(BR)

$(FEATHER_OUT)/.config: external/configs/feather_$(BOARD)_defconfig
	$(BR) feather_$(BOARD)_defconfig

%:
	$(BR) $@

.PHONY: all
