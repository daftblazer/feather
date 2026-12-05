#!/bin/sh
# Puts the boot menu next to the kernel; runs after the target tree is assembled.
set -e
BOARD_DIR="$(dirname "$0")"
install -m 0644 -D "$BOARD_DIR"/extlinux.conf "$TARGET_DIR"/boot/extlinux/extlinux.conf
# The root is read-only: the cartridge card needs its mount point in the image.
mkdir -p "$TARGET_DIR"/cart
