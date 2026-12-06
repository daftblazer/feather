# Feather

Feather is a tiny OS for retro handhelds that boots straight into one game. There's no menu
and no game list: the game goes on an SD card that works like a cartridge. To play something
else, swap the card. Read more about the [philosophy](PHILOSOPHY.md).

It runs on two devices:

| | Anbernic RG353VS | Anbernic RG DS |
|---|---|---|
| Chip | Rockchip RK3566, 1 GB | Rockchip RK3568 |
| Where Feather lives | SD card in slot 1 | internal eMMC (replaces Android) |
| Cartridge | SD card in slot 2 | SD card in the slot |
| Games | Game Boy, Game Boy Color, Game Boy Advance | the same, plus Nintendo DS on both screens with touch |
| Power-on to the game | about **1.6 s** | about **1.1 s** (GB/GBA), **1.2 s** (DS) |

| | |
|---|---|
| Emulators | Gambatte (GB/GBC), mGBA (GBA), DSperate's core (DS) |
| Base | Buildroot, mainline Linux 7.3, U-Boot 2026.10, TF-A |
| Feather's own parts | `feather-init` (PID 1) and `feather-play` (the one game player: libretro cores and the DS core, display, sound, input, saves) in Rust; `feather-ds` (DSperate's DS core as a shared library with a C interface) in C++ |

## Boot time

Measured on the device with the SoC's timers, from reset to the first frame sent to the screen.
The steps below were measured on the RG353VS; the RG DS uses the same approach.

| Version (RG353VS) | Power-on to first frame |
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
each device actually uses. There's no networking, HDMI, Wi-Fi, GPU or module support (the RG DS
kernel has USB, only for a live log over the cable while developing).
The image is 6.2 MB, and it's LZ4-compressed in the FIT, so SPL only reads about 3 MB.

**A compressed rootfs.** The whole system is a 6.3 MB read-only EROFS image (LZ4).

**No UHS tuning.** The SD cards' UHS-I mode spends 130-270 ms tuning at every boot. That's
more than it saves on the few MB Feather reads, so both slots run in plain high-speed mode.

**The game is the first program.** `feather-init` mounts the cartridge and starts the
emulator. There's no systemd, shell or login.

**Starting things in parallel.** A panel takes about 0.4-0.55 s to power up, so init turns it on
right away (a non-blocking mode-set, so the RG DS's two panels power up side by side) and passes
the open display to the emulator. The settings partition gets mounted while the cartridge card is
still being detected, and the sound starts after the first frame, not before it.

## Download

RG353VS: grab `feather-<version>-rg353vs.img.xz` from the
[Releases](https://github.com/daftblazer/feather/releases) page and write it to a microSD card
with [balenaEtcher](https://etcher.balena.io/) or Raspberry Pi Imager (both take the `.xz`
file as is), or from a terminal:

```sh
xzcat feather-0.1-alpha-rg353vs.img.xz | sudo dd of=/dev/sdX bs=4M conv=fsync status=progress
```

Put the card in slot 1, a cartridge card in slot 2, and power on. There's no download for the
RG DS yet: build it and write it as described under [Anbernic RG DS](#anbernic-rg-ds).

## Using it

**Making a cartridge:** format an SD card as FAT32 or exFAT and put exactly one `.gb`, `.gbc`
or `.gba` file (on the RG DS also `.nds`) in the top folder; games in subfolders are ignored.
Saves are written next to it as `<game>.sav`; for GB/GBA a RetroArch `<game>.srm` is used instead
when the card has no `.sav`, so the card keeps working in both. If the card is empty or has more
than one game, Feather tells you on screen.

| Button | What it does |
|---|---|
| Power | Turns off. The game's own save is written to the cartridge first; there are no save states yet. |
| Volume up / down | Volume |
| F + volume up / down | Brightness |
| Hold Select at power-on | Hardware test screen (buttons, sticks, sound) |

Volume and brightness are remembered between boots. On the RG DS, closing the lid does the same
as the power button.

**DS games (RG DS):** both screens, touch on the bottom one, through DSperate's emulator core with
Feather's own player: no menus or on-screen messages, the game is the first thing you see. Game
Boy and GBA games use the top screen; the bottom one stays off.

**BIOS files:** optional for every system here: without them GB/GBA games skip the boot
animation, and DS games start through DSperate's built-in BIOS replacement. Feather doesn't
include any games or BIOS files.

- RG353VS: plug the system card into a PC and it shows up as a drive called `FEATHER`. Put your
  dumps in its `bios` folder (`gb_bios.bin`, `gbc_bios.bin`, `gba_bios.bin`).
- RG DS: the system is on the internal eMMC, which a PC doesn't see, so BIOS files go in at build
  time (`FEATHER_BIOS_DIR`, below; for DS `bios7.bin`, `bios9.bin`, `firmware.bin`, or the
  `biosnds7.bin`, `biosnds9.bin`, `dsfirmware.bin` names other emulators use).

**Logs:** the `FEATHER` drive has `feather-log.txt`, the log from the last boot. To get the log on
the cartridge instead (handy while testing, and the only way on the RG DS), put an empty
`feather-log.txt` on the cartridge card: Feather overwrites it at every power-off. On the RG DS
the log also streams live over the USB-C cable (see [Anbernic RG DS](#anbernic-rg-ds)).

## Building

```sh
git submodule update --init
make
```

This builds the RG353VS image, `build/rg353vs/images/sdcard.img`. You'll need the usual Buildroot host
tools (make, gcc, wget, bc, cpio, rsync, perl, python3, unzip, file). The first build
compiles a whole toolchain, so it takes a while.

To put BIOS files on the `FEATHER` partition at build time, point `FEATHER_BIOS_DIR` at a
folder with your own dumps (leave it unset for an image you share):

```sh
FEATHER_BIOS_DIR=/path/to/bios make
```

The kernel config lives in `external/board/rg353vs/linux.config`. After changing it, run
`tools/kernel-config.sh rg353vs KERNEL_SOURCE_DIR` to regenerate `linux.defconfig`.

### Anbernic RG DS

```sh
make BOARD=rg-ds
```

The RG DS build uses a newer toolchain (GCC 15, Bootlin's bleeding-edge one) because DSperate's
core is built with its profile-guided optimisation data, which needs that compiler. The build
checks the profile matches and stops if it doesn't.

Feather replaces Android on the RG DS's internal eMMC. There is no installer yet: writing it takes
`rkdeveloptool` and a PC. Back up the eMMC first (`rkdeveloptool rl`) if you might want Android
back.

This builds into `build/rg-ds/images/`:

- `emmc.img`: the whole system for the internal eMMC, written from maskrom (USB) mode, whole disk
  from sector 0. Later updates only need `falcon.itb` (kernel and device tree, at sector 16384)
  and `rootfs.erofs` (the system, at sector 65536); settings and logs are kept.
- `usb-loader.bin`: `rkdeveloptool db usb-loader.bin` runs Feather's SPL from RAM over USB without
  touching the eMMC (its payload is U-Boot proper, not the falcon kernel FIT).
- `devcard.img`: an SD card for bring-up while Android is still on the eMMC. Does not boot yet:
  Anbernic's loader with this U-Boot hangs before Linux.

**Maskrom mode:** with a USB cable in the charging port, hold VOLUME DOWN while the device powers
on. This works whatever is on the eMMC, so a bad system can always be replaced. To write:

```sh
rkdeveloptool db LOADER.bin            # Rockchip's RK3568 USB loader (rkbin's boot_merger)
rkdeveloptool wl 0 emmc.img            # first time; later: wl 16384 falcon.itb, wl 65536 rootfs.erofs
rkdeveloptool rd                       # reboot into Feather
```

**Booting an SD card instead:** holding the front button with the Anbernic logo at power-on makes
SPL boot the card in the SD slot, if that holds a U-Boot FIT at 8 MiB (a ROCKNIX card); otherwise
SPL goes straight to the eMMC (the slot holds the cartridge, so trying it at every boot would cost
time).

**Live log over USB:** with the cable in, the RG DS shows up on a PC as a USB serial port carrying
the whole log (kernel, `feather-init`, the players) as it happens. Install
`tools/70-feather-devlink.rules` in `/etc/udev/rules.d/` (it makes the port `/dev/feather`,
readable by the logged-in user) and run `tools/devlog.sh FILE`, which appends each boot's log to
FILE.

The eMMC already has room for a second system (an empty slot B: kernel space at 20 MiB and
a 128 MiB partition after the first system) for A/B updates later.

## Flashing

RG353VS: write the image to the card for slot 1 (the RG DS is written over USB, above). Double-check the device name, because `dd` will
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

- The RG353VS device tree is set up for units with the Sitronix ST7703 panel and 1 GB of RAM.
  If yours has the NewVision NV3051D panel, remove the `&panel` override in
  `external/board/rg353vs/rk3566-feather-rg353vs.dts`.
- No battery warning, rumble or headphone switching yet.
- The RG DS has no installer and no download yet: it's written with `rkdeveloptool`.
- DS games start on a plain white screen for a moment, as on a real DS while a game sets up.

## Planned

- F + power (or closing the RG DS lid) saves exactly where you are and the next boot picks up
  there (a resume point stored on the cartridge card). Power alone stays a normal power-off.
- More emulators, starting with PlayStation.
- One player for every system (today GB/GBA and DS have separate ones).
- GPU support (for PS1 and shaders). Game Boy games will keep booting just as fast.
- Battery warnings, rumble and headphone switching.

## License

Feather's own code is GPL-3.0-or-later (see `LICENSE`); it was MIT up to v0.1-alpha and moved to
the GPL so its DS player can build on DSperate's core (GPL-3.0). The Linux and U-Boot patches in
`external/board/*/patches` are GPL-2.0, like the projects they patch. Buildroot, Linux, U-Boot,
TF-A, Gambatte (GPL-2.0), mGBA (MPL-2.0) and DSperate (GPL-3.0) keep their own licenses.

## Thanks

Buildroot, everyone working on mainline Rockchip support in Linux and U-Boot, Chris Morgan
for the RG353 U-Boot fixes, the ROCKNIX project (two of the U-Boot patches come from there),
the Gambatte and mGBA developers, and beebono for DSperate.
