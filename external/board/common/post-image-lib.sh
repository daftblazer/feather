# Shared by the boards' post-image.sh (sourced, not run). Working directory: $BINARIES_DIR.

# falcon_itb TEMPLATE OUT: builds the FIT SPL loads instead of U-Boot proper (TF-A's segments, the
# kernel and its device tree), from TEMPLATE (falcon.its.in with @ATF_IMAGES@ / @ATF_LOADABLES@)
# and bl31.elf, Image and the device tree the template names.
falcon_itb() {
	template=$1 out=$2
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
		"$template" > falcon.its
	# LZ4 (independent blocks, the default, as U-Boot's unpacker wants): SPL reads ~half the bytes
	"$HOST_DIR"/bin/lz4 -q -f -9 --no-frame-crc Image Image.lz4
	# External data, 512-byte aligned: SPL reads each image straight from the card.
	"$HOST_DIR"/bin/mkimage -E -B 0x200 -f falcon.its "$out" >/dev/null
	rm -f atf-*.bin atf-segments.txt Image.lz4
}

# feather_vfat BOARD_DIR: the FEATHER partition, FAT, so any PC can open it. Users put BIOS files in
# bios/; a build with FEATHER_BIOS_DIR copies the builder's own dumps there (never part of the
# repository).
feather_vfat() {
	board_dir=$1
	rm -f feather.vfat
	dd if=/dev/zero of=feather.vfat bs=1M count=64 status=none
	"$HOST_DIR"/sbin/mkfs.vfat -F 32 -n FEATHER feather.vfat >/dev/null
	export MTOOLS_SKIP_CHECK=1
	"$HOST_DIR"/bin/mmd -i feather.vfat ::bios
	sed 's/$/\r/' "$board_dir"/bios-readme.txt > bios-readme.txt
	"$HOST_DIR"/bin/mcopy -i feather.vfat bios-readme.txt ::bios/README.txt
	rm -f bios-readme.txt
	if [ -n "${FEATHER_BIOS_DIR:-}" ]; then
		for f in gb_bios.bin gbc_bios.bin gba_bios.bin; do
			if [ -f "$FEATHER_BIOS_DIR/$f" ]; then
				"$HOST_DIR"/bin/mcopy -i feather.vfat "$FEATHER_BIOS_DIR/$f" ::bios/"$f"
			else
				echo "post-image: $f not found in FEATHER_BIOS_DIR" >&2
			fi
		done
		# DS dumps (RG DS only), under the names DSperate's configuration reads; builders often
		# keep them under the biosnds/dsfirmware names other emulators use.
		if [ "${BOARD_NAME:-}" = rg-ds ]; then
			for pair in bios9.bin:biosnds9.bin bios7.bin:biosnds7.bin firmware.bin:dsfirmware.bin; do
				dst=${pair%%:*} alt=${pair#*:}
				for src in "$FEATHER_BIOS_DIR/$dst" "$FEATHER_BIOS_DIR/$alt"; do
					if [ -f "$src" ]; then
						"$HOST_DIR"/bin/mcopy -i feather.vfat "$src" ::bios/"$dst"
						break
					fi
				done
			done
		fi
	fi
}
