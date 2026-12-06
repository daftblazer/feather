Feather BIOS folder
===================

Put BIOS and boot ROM files in this folder. File names must match exactly (lowercase).

Game Boy          gb_bios.bin     optional: plays the original boot animation
Game Boy Color    gbc_bios.bin    optional: plays the original boot animation
Game Boy Advance  gba_bios.bin    optional: plays the boot animation; without it mGBA
                                  uses its built-in replacement BIOS
Nintendo DS       bios9.bin       optional (RG DS): the ARM9 BIOS
(RG DS only)      bios7.bin       optional: the ARM7 BIOS
                  firmware.bin    optional: the DS firmware (your name, language)
                                  Without them DSperate uses its built-in replacement
                                  BIOS and firmware, which play almost every game.

Feather does not include any BIOS files. Use dumps from your own hardware.
