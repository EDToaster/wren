/* nice!nano v2 / nRF52840 memory map compatible with Adafruit nRF52 UF2 Bootloader
 *
 * 0x00000000 .. 0x00026000 (152 KB): MBR + legacy SoftDevice S140 slot (untouched)
 * 0x00026000 .. 0x000EC000 (792 KB): Application FLASH (Wren firmware)
 * 0x000EC000 .. 0x000F4000 ( 32 KB): Persistent storage (sequential-storage: bonds + config)
 * 0x000F4000 .. 0x00100000 ( 48 KB): Adafruit nRF52 UF2 Bootloader (protected)
 */
MEMORY
{
    FLASH : ORIGIN = 0x00026000, LENGTH = 0x000C6000
    RAM   : ORIGIN = 0x20000000, LENGTH = 256K
}

_storage_start = 0x000EC000;
_storage_end   = 0x000F4000;
