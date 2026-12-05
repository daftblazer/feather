# Feather

A one-game handheld OS. Power on, and the game is running: no menu, no list, no frontend.
The system lives on the SD card in slot 1; the game lives on its own card in slot 2, the
"cartridge". Swap the card to swap the game.

First device: Anbernic RG353VS (Rockchip RK3566). Built with Buildroot on mainline Linux 7.3,
U-Boot 2026.10 and Trusted Firmware-A, with a small init and libretro frontend written in Rust.
Nothing is in the system that the game doesn't need.

**Boot time: about 1.6 s from power-on to the game's first frame**, measured on the device
(the chip's own timers, from reset to the first frame handed to the display).

## Why it boots fast

The rule was to cut everything that isn't the game, then start what's left in parallel. Every
change was timed on the device; the boot went from 11.5 s to 3.5 s to 1.6 s.

- **No full bootloader.** The usual chain is SPL (a tiny first-stage loader), then U-Boot,
  then Linux. U-Boot alone took about 1.6 s. Here SPL loads TF-A and Linux directly from a
  FIT image ("falcon" boot, `patches/uboot/0003`). The device-tree changes U-Boot would make
  at every boot are made at build time instead (`rk3566-feather-rg353vs.dts`).
- **A small, compressed kernel.** Built up from `allnoconfig` with only the drivers this
  device uses (`linux.config`): no networking, USB, HDMI, Wi-Fi, GPU or modules. 6.2 MB, and
  LZ4-compressed in the FIT so SPL reads about 3 MB from the card (`patches/uboot/0004`).
- **A compressed, read-only system partition.** LZ4 EROFS, 6.3 MB for everything.
- **Plain high-speed SD mode.** The UHS-I mode spends 130-270 ms per card tuning at every
  boot, more than its faster reads save on the few MB Feather loads.
- **The game is the first program.** `feather-init` (PID 1) mounts the cartridge and starts
  `feather-play` directly: no systemd, shell or login.
- **Parallel start.** The panel's power-up sequence takes about 0.4 s, so init switches it
  on in the background as soon as it starts and hands the open display to the player. The
  settings partition mounts while the cartridge card is still being detected.

## Using it

- **Cartridge:** a FAT32 or exFAT SD card with exactly one `.gb`, `.gbc` or `.gba` file in
  its top folder. In-game saves are written next to it as `<rom>.sav`. Anything else on the
  card (none, or several ROMs) gets a clear message on screen.
- **Power:** pressing power saves the game's battery RAM, unmounts the cartridge and powers
  off. A crashing game is restarted a few times before a message is shown.
- **Volume:** the volume keys. **Brightness:** hold F and press volume up/down. Both are
  kept on the system card's settings partition.
- **Hardware test:** hold SELECT while powering on (buttons, sticks, sound).
- **Boot log:** every boot writes `feather-log.txt` (timings, drivers, kernel log) to the
  system card's settings partition (`FEATHERDATA`).

Gambatte runs GB/GBC games and mGBA runs GBA games. If you provide your own boot ROM dumps,
the Game Boy boot animation plays (see Build). Feather ships no ROMs or BIOS files.

## Build

    git submodule update --init
    make                      # image: build/rg353vs/images/sdcard.img

Optional: `FEATHER_BIOS_DIR=/path/to/dumps make` copies `gb_bios.bin`, `gbc_bios.bin` and
`gba_bios.bin` from that folder into the image.

The host needs Buildroot's usual tools (make, gcc, wget, bc, cpio, rsync, perl, python3,
unzip, file). The first build downloads and compiles a toolchain and takes a while.
`tools/kernel-config.sh` regenerates `linux.defconfig` from the readable `linux.config`.

## Flash

Write the image to the slot-1 card. Check the device name first; `dd` overwrites whatever
it is pointed at.

    sudo dd if=build/rg353vs/images/sdcard.img of=/dev/sdX bs=4M conv=fsync status=progress

Card layout: SPL at 32 KiB, the boot FIT (TF-A + kernel + device tree) at 8 MiB, the system
partition at 32 MiB (128 MiB), the settings partition after it. Writing only the first
160 MiB (`count=40`) updates the system and keeps the settings.

## Limits

- The baked-in device tree is for RG353VS units with the Sitronix ST7703 panel ("panel v2")
  and 1 GB of RAM. For the NewVision NV3051D panel, drop the `&panel` override in
  `rk3566-feather-rg353vs.dts`.
- No suspend, battery warning, rumble or headphone switching yet.
- GBA support is built in but has not been tried on the device yet.

## Licences

Feather's own code (`feather-init`, `feather-play`, the build scripts) is MIT, see
`LICENSE`. The patches under `external/board/rg353vs/patches` change GPL-2.0 projects (Linux,
U-Boot) and are under GPL-2.0. Buildroot, the kernel, U-Boot, TF-A and the emulator cores
(Gambatte GPL-2.0, mGBA MPL-2.0) keep their own licences.

## Thanks

Buildroot, the mainline Linux and U-Boot Rockchip work, Chris Morgan's RG353 U-Boot fixes,
the ROCKNIX project (where Feather's two carried U-Boot patches come from), and the Gambatte
and mGBA authors.
