#!/bin/sh
# Puts the boot menu next to the kernel; runs after the target tree is assembled.
set -e
BOARD_DIR="$(dirname "$0")"
install -m 0644 -D "$BOARD_DIR"/extlinux.conf "$TARGET_DIR"/boot/extlinux/extlinux.conf
