# Rivet: thin wrapper around Buildroot with the Rivet external tree.
# Output goes to $(RIVET_OUT) (default build/<board>), downloads to $(RIVET_DL).
BOARD     ?= rg353vs
RIVET_OUT ?= $(CURDIR)/build/$(BOARD)
RIVET_DL  ?= $(CURDIR)/dl
BR = $(MAKE) -C buildroot O=$(RIVET_OUT) BR2_EXTERNAL=$(CURDIR)/external BR2_DL_DIR=$(RIVET_DL)

all: $(RIVET_OUT)/.config
	$(BR)

$(RIVET_OUT)/.config: external/configs/rivet_$(BOARD)_defconfig
	$(BR) rivet_$(BOARD)_defconfig

%:
	$(BR) $@

.PHONY: all
