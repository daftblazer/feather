#!/bin/sh
# Builds falcon.itb (what SPL loads instead of U-Boot proper: TF-A's segments, the kernel and its
# device tree) and the FEATHER partition, then the card image.
set -e
BOARD_DIR="$(realpath "$(dirname "$0")")"
TOP="$(pwd)"
cd "$BINARIES_DIR"

. "$BOARD_DIR"/../common/post-image-lib.sh
falcon_itb "$BOARD_DIR"/falcon.its.in falcon.itb
feather_vfat "$BOARD_DIR"/../common

cd "$TOP"
exec support/scripts/genimage.sh "$@"
