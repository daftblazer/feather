#!/bin/sh
# Runs after the target tree is assembled.
set -e
BOARD_DIR="$(dirname "$0")"


# GCC's gdb helper for libstdc++: no debugger here, and it carries the build machine's paths.
rm -f "$TARGET_DIR"/usr/lib/libstdc++.so.*-gdb.py
