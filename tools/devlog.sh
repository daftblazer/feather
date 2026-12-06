#!/bin/sh
# Reads Feather's live log from the USB cable (see tools/70-feather-devlink.rules) into FILE, one boot
# after another, until stopped. Usage: tools/devlog.sh FILE
set -u
OUT=${1:?log file}
while :; do
  while [ ! -e /dev/feather ]; do sleep 0.2; done
  stty -F /dev/feather raw -echo 2>/dev/null
  echo "=== device connected $(date +%T)" >> "$OUT"
  cat /dev/feather >> "$OUT" 2>/dev/null
  echo "=== device gone $(date +%T)" >> "$OUT"
  sleep 0.5
done
