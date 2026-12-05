#!/bin/sh
# Builds falcon.itb (what SPL loads instead of U-Boot proper: TF-A's segments, the kernel and its
# device tree), then the card image.
set -e
BOARD_DIR="$(realpath "$(dirname "$0")")"
TOP="$(pwd)"
cd "$BINARIES_DIR"

# TF-A's loadable ELF segments, each as its own FIT image (as U-Boot's binman does).
images="" loadables="" n=0
entry=$("$HOST_DIR"/bin/aarch64-linux-readelf -h bl31.elf | awk '/Entry point/ {print $NF}')
"$HOST_DIR"/bin/aarch64-linux-readelf -lW bl31.elf | awk '$1 == "LOAD" {print $2, $4, $5}' > atf-segments.txt
while read -r off addr size; do
	n=$((n + 1))
	dd if=bl31.elf of="atf-$n.bin" bs=1 skip=$((off)) count=$((size)) status=none
	images="$images
		atf-$n {
			description = \"TF-A BL31 segment $n\";
			data = /incbin/(\"atf-$n.bin\");
			type = \"firmware\";
			os = \"arm-trusted-firmware\";
			arch = \"arm64\";
			compression = \"none\";
			load = <$addr>;"
	[ $n = 1 ] && images="$images
			entry = <$entry>;"
	images="$images
		};"
	[ $n -gt 1 ] && loadables="$loadables, \"atf-$n\""
done < atf-segments.txt
[ $n -gt 0 ] || { echo "post-image: no LOAD segments in bl31.elf" >&2; exit 1; }

awk -v imgs="$images" -v loads="$loadables" '{ gsub(/@ATF_LOADABLES@/, loads); if ($0 ~ /@ATF_IMAGES@/) print imgs; else print }' \
	"$BOARD_DIR"/falcon.its.in > falcon.its
# LZ4 (independent blocks, the default, as U-Boot's unpacker wants): SPL reads ~half the bytes
"$HOST_DIR"/bin/lz4 -q -f -9 --no-frame-crc Image Image.lz4
# External data, 512-byte aligned: SPL reads each image straight from the card.
"$HOST_DIR"/bin/mkimage -E -B 0x200 -f falcon.its falcon.itb >/dev/null
rm -f atf-*.bin atf-segments.txt Image.lz4

cd "$TOP"
exec support/scripts/genimage.sh "$@"
