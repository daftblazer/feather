#!/bin/sh
# Puts the boot menu next to the kernel; runs after the target tree is assembled.
set -e
BOARD_DIR="$(dirname "$0")"
install -m 0644 -D "$BOARD_DIR"/extlinux.conf "$TARGET_DIR"/boot/extlinux/extlinux.conf

# Boot ROMs from the builder's own dumps; they are never part of the repository. Without
# FEATHER_BIOS_DIR the cores simply skip the boot animation.
if [ -n "${FEATHER_BIOS_DIR:-}" ]; then
	for f in gb_bios.bin gbc_bios.bin gba_bios.bin; do
		if [ -f "$FEATHER_BIOS_DIR/$f" ]; then
			install -m 0644 -D "$FEATHER_BIOS_DIR/$f" "$TARGET_DIR/usr/share/feather/system/$f"
		else
			echo "post-build: $f not found in FEATHER_BIOS_DIR" >&2
		fi
	done
fi
