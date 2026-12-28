/* Seeed XIAO nRF52840 memory map compatible with its stock Adafruit nRF52 UF2 Bootloader
 *
 * 0x00000000 .. 0x00027000 (156 KB): MBR + SoftDevice S140 v7 slot (untouched)
 * 0x00027000 .. 0x000EC000 (788 KB): Application FLASH (Wren firmware)
 * 0x000EC000 .. 0x000F4000 ( 32 KB): Persistent storage (sequential-storage: bonds + config)
 * 0x000F4000 .. 0x00100000 ( 48 KB): Adafruit nRF52 UF2 Bootloader (protected)
 */
MEMORY
{
    FLASH : ORIGIN = 0x00027000, LENGTH = 0x000C5000
    RAM   : ORIGIN = 0x20000000, LENGTH = 256K
}

_storage_start = 0x000EC000;
_storage_end   = 0x000F4000;

/* Anomaly 198: keep the two SPIM3 TX buffers in separate 8 KiB AHB
 * slaves. A screenless build contributes no input here. RAM0/1 precede
 * .data, so guard_ram never switches them off. RAM3 holds the bootloader
 * word at 0x20007F7C and must not be used for either buffer. */
SECTIONS {
    .spim3 (NOLOAD) : {
        *(.spim3)
    } > RAM
} INSERT BEFORE .data;
ASSERT(SIZEOF(.spim3) == 0 ||
       (ADDR(.spim3) == 0x20000000 && SIZEOF(.spim3) == 16K),
       "SPIM3 buffers must own RAM0 and RAM1")
