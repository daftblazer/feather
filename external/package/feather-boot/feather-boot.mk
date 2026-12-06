################################################################################
#
# feather-boot: pulls in the host tools post-image.sh uses for falcon.itb
#
################################################################################

FEATHER_BOOT_SOURCE =
FEATHER_BOOT_VERSION = 1
FEATHER_BOOT_LICENSE = GPL-3.0-or-later
FEATHER_BOOT_DEPENDENCIES = host-lz4 host-uboot-tools linux uboot

$(eval $(generic-package))
