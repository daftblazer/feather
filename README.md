# Feather

Feather is a tiny OS for retro handhelds that boots straight into one game. There's no menu
and no game list. The system goes on the SD card in slot 1, and the game goes on a second card
in slot 2, like a cartridge. To play something else, swap the card.

It currently runs on the **Anbernic RG353VS** and gets from power-on to the game in about
**1.6 seconds**.

| | |
|---|---|
| Device | Anbernic RG353VS (Rockchip RK3566, 1 GB) |
| Games | Game Boy, Game Boy Color (Gambatte), Game Boy Advance (mGBA) |
| Base | Buildroot, mainline Linux 7.3, U-Boot 2026.10, TF-A |
| Feather's own parts | `feather-init` (PID 1) and `feather-play` (libretro frontend), both in Rust |

## Boot time

Measured on the device with the SoC's timers, from reset to the first frame sent to the screen.

| Version | Power-on to first frame |
|---|---|
| Generic arm64 kernel, full U-Boot | 11.5 s |
| Custom minimal kernel | 3.5 s |
| Falcon boot, compressed kernel and rootfs, early panel start | **1.6 s** |

### How

**Skipping U-Boot.** Normally the chip runs SPL (a small first-stage loader), then U-Boot,
then Linux, and U-Boot alone took about 1.6 s. Feather patches SPL to load TF-A and Linux
straight from a FIT image ("falcon" boot). The device-tree fixups U-Boot would normally do at
boot are baked in at build time.

**A small kernel.** The kernel config starts from `allnoconfig` and only adds the drivers
this device actually uses. There's no networking, USB, HDMI, Wi-Fi, GPU or module support.
The image is 6.2 MB, and it's LZ4-compressed in the FIT, so SPL only reads about 3 MB.

**A compressed rootfs.** The whole system is a 6.3 MB read-only EROFS image (LZ4).

**No UHS tuning.** The SD cards' UHS-I mode spends 130-270 ms tuning at every boot. That's
more than it saves on the few MB Feather reads, so both slots run in plain high-speed mode.

**The game is the first program.** `feather-init` mounts the cartridge and starts the
emulator. There's no systemd, shell or login.

**Starting things in parallel.** The panel takes about 0.4 s to power up, so init turns it on
in the background right away and passes the open display to the emulator. The settings
partition gets mounted while the cartridge card is still being detected.

## Download

Grab `feather-<version>-rg353vs.img.xz` from the
[Releases](https://github.com/daftblazer/feather/releases) page and write it to a microSD card
with [balenaEtcher](https://etcher.balena.io/) or Raspberry Pi Imager (both take the `.xz`
file as is), or from a terminal:

```sh
xzcat feather-0.1-alpha-rg353vs.img.xz | sudo dd of=/dev/sdX bs=4M conv=fsync status=progress
```

Put the card in slot 1, a cartridge card in slot 2, and power on.

## Using it

**Making a cartridge:** format an SD card as FAT32 or exFAT and put exactly one `.gb`, `.gbc`
or `.gba` file (on the RG DS also `.nds`) in the top folder; games in subfolders are ignored. Saves are written next to it as `<game>.sav`; a RetroArch `<game>.srm` is used instead
when the card has no `.sav`, so the card keeps working in both. If the card
is empty or has more than one game, Feather tells you on screen.

| Button | What it does |
|---|---|
| Power | Turns off. The game's own save is written to the cartridge first; there are no save states yet. |
| Volume up / down | Volume |
| F + volume up / down | Brightness |
| Hold Select at power-on | Hardware test screen (buttons, sticks, sound) |

Volume and brightness are remembered between boots. On the RG DS, closing the lid saves and
turns the device off.

**DS games (RG DS):** both screens, touch on the bottom one, through DSperate's emulator core with
Feather's own player (no menus or on-screen messages). One difference from a real DS, on purpose:
a DS shows plain white while a game sets up (up to a few seconds); Feather keeps the screens dark
until the game's first picture instead.

**BIOS files:** plug the system card into a PC and it shows up as a drive called `FEATHER`.
Put your BIOS dumps in its `bios` folder (`gb_bios.bin`, `gbc_bios.bin`, `gba_bios.bin`; for DS
`bios7.bin`, `bios9.bin`, `firmware.bin`). They
are optional for these systems: without them games just skip the boot animation. Feather
doesn't include any games or BIOS files. The same drive also has `feather-log.txt`, the log
from the last boot. To get the log on the cartridge instead (handy while testing), put an empty
`feather-log.txt` on the cartridge card: Feather overwrites it at every power-off.

## Building

```sh
git submodule update --init
make
```

The image ends up at `build/rg353vs/images/sdcard.img`. You'll need the usual Buildroot host
tools (make, gcc, wget, bc, cpio, rsync, perl, python3, unzip, file). The first build
compiles a whole toolchain, so it takes a while.

To put BIOS files on the `FEATHER` partition at build time, point `FEATHER_BIOS_DIR` at a
folder with your own `gb_bios.bin`, `gbc_bios.bin` and/or `gba_bios.bin` dumps (leave it unset
for an image you share):

```sh
FEATHER_BIOS_DIR=/path/to/bios make
```

The kernel config lives in `external/board/rg353vs/linux.config`. After changing it, run
`tools/kernel-config.sh rg353vs KERNEL_SOURCE_DIR` to regenerate `linux.defconfig`.

### Anbernic RG DS

```sh
make BOARD=rg-ds
```

Feather replaces Android on the RG DS's internal eMMC and runs the game on the top screen,
from power-on to the first frame in about **1.1 seconds**. There is no installer yet: writing it
takes `rkdeveloptool` and a PC.

This builds into `build/rg-ds/images/`:

- `emmc.img`: the system for the internal eMMC. It replaces Android, and there is no SD-card
  install: write it from maskrom (USB) mode with `rkdeveloptool`, whole disk from sector 0.
  Holding the front button with the Anbernic logo at power-on makes SPL boot the card in the SD
  slot instead, if that holds a U-Boot FIT at 8 MiB (a ROCKNIX card); otherwise SPL goes straight
  to the eMMC (the slot holds the cartridge, so trying it at every boot would cost time).
- `devcard.img`: an SD card for bring-up while Android is still on the eMMC. Anbernic's loader
  loads U-Boot from it, which starts Feather with a device tree that hides the eMMC. Does not
  boot yet: Anbernic's loader with this U-Boot hangs before Linux (black screens).
- `usb-loader.bin`: `rkdeveloptool db usb-loader.bin` runs Feather's SPL from RAM over USB without
  touching the eMMC (its payload is U-Boot proper, not the falcon kernel FIT).

The eMMC already has room for a second system (an empty slot B: kernel space at 20 MiB and
a 128 MiB partition after the first system) for A/B updates later.

Holding VOLUME DOWN while the device powers on sends it back to USB maskrom mode, so a bad
system on the eMMC can always be replaced. The game runs on the top screen; the bottom one stays off.

## Flashing

Write the image to the card for slot 1. Double-check the device name, because `dd` will
overwrite whatever you point it at.

```sh
sudo dd if=build/rg353vs/images/sdcard.img of=/dev/sdX bs=4M conv=fsync status=progress
```

Adding `count=40` only writes the first 160 MB, which updates the system and keeps your
settings and BIOS files.

<details>
<summary>Card layout</summary>

| Offset | Contents |
|---|---|
| 32 KiB | TPL + SPL (`idbloader.img`) |
| 8 MiB | FIT: TF-A, kernel, device tree |
| 32 MiB | System partition, EROFS (128 MiB) |
| 160 MiB | Settings partition `FEATHERDATA`, ext4 (16 MiB) |
| 176 MiB | `FEATHER`, FAT32 (64 MiB): `bios/` and `feather-log.txt` |
</details>

## Known limits

- The device tree is set up for RG353VS units with the Sitronix ST7703 panel and 1 GB of RAM.
  If yours has the NewVision NV3051D panel, remove the `&panel` override in
  `external/board/rg353vs/rk3566-feather-rg353vs.dts`.
- No suspend, battery warning, rumble or headphone switching yet.
- GBA support is built in but hasn't been tested on the device yet.

## Planned

- Power off and pick up right where you left off (save states on power-off).
- More emulators, starting with PlayStation.
- GPU support (for PS1 and shaders). Game Boy games will keep booting just as fast.
- Suspend and resume, battery warnings, rumble and headphone switching.

## License

Feather's own code is GPL-3.0-or-later (see `LICENSE`); it was MIT up to v0.1-alpha and moved to
the GPL so its DS player can build on DSperate's core (GPL-3.0). The Linux and U-Boot patches in
`external/board/*/patches` are GPL-2.0, like the projects they patch. Buildroot, Linux, U-Boot,
TF-A, Gambatte (GPL-2.0), mGBA (MPL-2.0) and DSperate (GPL-3.0) keep their own licenses.

## Thanks

Buildroot, everyone working on mainline Rockchip support in Linux and U-Boot, Chris Morgan
for the RG353 U-Boot fixes, the ROCKNIX project (two of the U-Boot patches come from there),
and the Gambatte and mGBA developers.
