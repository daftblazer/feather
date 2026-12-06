#!/bin/sh
# Builds falcon.itb (what SPL loads from the eMMC instead of U-Boot proper), the development card's
# boot partition, usb-loader.bin, then the disk images (emmc.img, devcard.img).
set -e
BOARD_DIR="$(realpath "$(dirname "$0")")"
TOP="$(pwd)"
cd "$BINARIES_DIR"

. "$BOARD_DIR"/../common/post-image-lib.sh
falcon_itb "$BOARD_DIR"/falcon.its.in falcon.itb
BOARD_NAME=rg-ds feather_vfat "$BOARD_DIR"/../common

# U-Boot's own outputs that Buildroot does not install: U-Boot proper + TF-A as a regular FIT (the
# development card boots it) and the maskrom stages.
UBOOT_DIR=$(ls -d "$BUILD_DIR"/uboot-* | head -n 1)
for f in u-boot.itb u-boot-rockchip-usb471.bin u-boot-rockchip-usb472.bin; do
	cp "$UBOOT_DIR/$f" "$f"
done

# usb-loader.bin for `rkdeveloptool db`. boot_merger is rkbin's (a prebuilt host tool).
RKBIN_DIR=$(ls -d "$BUILD_DIR"/rockchip-rkbin-* | head -n 1)
"$RKBIN_DIR"/tools/boot_merger "$BOARD_DIR"/usb-loader.ini >/dev/null

# The development card's boot partition, read by U-Boot proper (bootflow scan finds extlinux.conf).
# The kernel is the plain Image (the falcon FIT holds the LZ4 one); the device tree hides the eMMC.
cat > extlinux.conf <<EOF
default feather
label feather
	linux /Image
	fdt /devcard.dtb
	append root=PARTUUID=46454443-01 rootfstype=erofs rootwait ro quiet
EOF
rm -f boot.vfat
dd if=/dev/zero of=boot.vfat bs=1M count=16 status=none
"$HOST_DIR"/sbin/mkfs.vfat -F 32 -n FEATHERBOOT boot.vfat >/dev/null
"$HOST_DIR"/bin/mmd -i boot.vfat ::extlinux
"$HOST_DIR"/bin/mcopy -i boot.vfat extlinux.conf ::extlinux/extlinux.conf
"$HOST_DIR"/bin/mcopy -i boot.vfat Image ::Image
"$HOST_DIR"/bin/mcopy -i boot.vfat rk3568-feather-rg-ds-devcard.dtb ::devcard.dtb
rm -f extlinux.conf

cd "$TOP"
exec support/scripts/genimage.sh "$@"
