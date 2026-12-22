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
