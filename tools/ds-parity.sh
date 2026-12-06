#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# The DS core's parity check: a headless run of a ROM through feather-play and the DS core library
# must print exactly the screen checksums recorded from the reference player.
#
#   tools/ds-parity.sh DSCORE.so ROM.nds REFERENCE.txt
#
# Environment: FEATHER_PLAY (the binary; default feather-play/target/release/feather-play),
# FEATHER_BIOS_DIR (a folder with bios7.bin, bios9.bin and firmware.bin; without it the core's
# built-in BIOS runs, which gives different checksums), FEATHER_FRAMES (default 3000).
# Prints nothing and exits 0 when the lines are identical to REFERENCE.txt.
#
# Host build of the core, no PGO (the PIC option is for a host compiler that defaults to PIE):
#   cmake -S <dsperate> -B <build> -G Ninja -DCMAKE_BUILD_TYPE=Release -DDSPERATE_SDL=OFF \
#         -DDSPERATE_HEADLESS=OFF -DDSPERATE_NET=OFF -DDSPERATE_CHEEVOS=OFF -DDSPERATE_TESTS=OFF \
#         -DDSPERATE_PGO=OFF -DCMAKE_POSITION_INDEPENDENT_CODE=ON \
#         -DDSPERATE_EXTRA_FRONTEND=<feather>/feather-ds
#   cmake --build <build> --target feather-dscore    # <build>/extra_frontend/libfeather-dscore.so
set -eu
[ $# -eq 3 ] || { sed -n '3,9p' "$0" >&2; exit 2; }
core=$1 rom=$2 ref=$3
here=$(cd "$(dirname "$0")/.." && pwd)
play=${FEATHER_PLAY:-$here/feather-play/target/release/feather-play}
bios=()
[ -n "${FEATHER_BIOS_DIR:-}" ] && bios=(--bios-dir "$FEATHER_BIOS_DIR")
"$play" "$core" "$rom" --headless "${FEATHER_FRAMES:-3000}" "${bios[@]}" 2>/dev/null | grep -E '^frame|^frames' | diff - "$ref"
