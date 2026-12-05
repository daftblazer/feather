# Feather

A one-game handheld OS. Power on, and the game is running: no menu, no list,
no frontend. The system lives on the card in slot 1; the game lives on its own
card in slot 2 (the cartridge). Swap the card to swap the game.

First device: Anbernic RG353VS (Rockchip RK3566). Built with Buildroot on
mainline Linux, U-Boot and Trusted Firmware; nothing in the system exists that
the game doesn't need.

## Build

    git submodule update --init
    make            # image: build/rg353vs/images/sdcard.img

Host needs Buildroot's usual tools (make, gcc, wget, bc, cpio, rsync, perl,
python3, unzip, file).

## Status

Stage 2: the cartridge runner (a ROM on the card in slot 2, played by feather-play with libretro cores).
