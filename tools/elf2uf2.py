#!/usr/bin/env python3
"""Zero-dependency ARM32 ELF -> UF2 converter for Wren's nRF52840 boards.

Validates that the image starts exactly at the board's application base and
that every loadable flash byte lies below 0x000EC000, so generated UF2 images
can never overwrite the SoftDevice/MBR region, persistent storage partition,
or the Adafruit nRF52 UF2 bootloader at 0x000F4000, and an image linked for
one board is never converted for the other.
"""

from __future__ import annotations

import argparse
import pathlib
import struct
import sys

UF2_MAGIC_START0 = 0x0A324655
UF2_MAGIC_START1 = 0x9E5D5157
UF2_MAGIC_END = 0x0AB16F30
UF2_FLAG_FAMILY_ID = 0x00002000
NRF52840_FAMILY_ID = 0xADA52840

# Application base: the end of the SoftDevice the stock bootloader ships with
# (S140 v6 on the nice!nano, S140 v7 on the XIAO). See firmware/memory/.
APP_FLASH_START = {
    "nice-nano": 0x00026000,
    "xiao-ble": 0x00027000,
}
APP_FLASH_END = 0x000EC000
BLOCK_PAYLOAD_SIZE = 256

ELF_HEADER_SIZE = 52
PROGRAM_HEADER_SIZE = 32
EM_ARM = 40
PT_LOAD = 1


def parse_elf_load_segments(elf: bytes, board: str) -> list[tuple[int, bytes]]:
    app_start = APP_FLASH_START[board]
    if len(elf) < 4 or elf[:4] != b"\x7fELF":
        raise ValueError("input is not an ELF file")
    if len(elf) < ELF_HEADER_SIZE:
        raise ValueError(f"truncated ELF header ({len(elf)} of {ELF_HEADER_SIZE} bytes)")
    ei_class, ei_data = elf[4], elf[5]
    (e_machine,) = struct.unpack_from("<H", elf, 18)
    if ei_class != 1 or ei_data != 1 or e_machine != EM_ARM:
        raise ValueError("expected 32-bit little-endian ARM ELF")

    e_phoff, _e_shoff, _e_flags, _e_ehsize, e_phentsize, e_phnum = struct.unpack_from(
        "<IIIHHH", elf, 28
    )
    if e_phnum and e_phentsize < PROGRAM_HEADER_SIZE:
        raise ValueError(f"program header entry size {e_phentsize} is below {PROGRAM_HEADER_SIZE}")
    if e_phoff + e_phnum * e_phentsize > len(elf):
        raise ValueError(
            f"truncated ELF: {e_phnum} program headers at offset 0x{e_phoff:x} "
            f"run past the end of the {len(elf)}-byte file"
        )

    segments: list[tuple[int, bytes]] = []
    for idx in range(e_phnum):
        off = e_phoff + idx * e_phentsize
        p_type, p_offset, p_vaddr, p_paddr, p_filesz, _p_memsz, _p_flags, _p_align = (
            struct.unpack_from("<IIIIIIII", elf, off)
        )
        if p_type != PT_LOAD or p_filesz == 0:
            continue
        if p_offset + p_filesz > len(elf):
            raise ValueError(
                f"truncated ELF: PT_LOAD segment {idx} (file offset 0x{p_offset:x}, "
                f"{p_filesz} bytes) runs past the end of the {len(elf)}-byte file"
            )
        # Use physical load address (p_paddr) so .data LMA in flash is placed correctly.
        load_addr = p_paddr
        data = elf[p_offset : p_offset + p_filesz]
        if load_addr < app_start or (load_addr + len(data)) > APP_FLASH_END:
            raise ValueError(
                f"PT_LOAD segment 0x{load_addr:08x}..0x{load_addr + len(data):08x} "
                f"falls outside safe {board} app flash [0x{app_start:08x}, 0x{APP_FLASH_END:08x})"
            )
        segments.append((load_addr, data))

    if not segments:
        raise ValueError("ELF contains no loadable flash segments")

    segments.sort(key=lambda s: s[0])
    for (prev_addr, prev_data), (addr, _data) in zip(segments, segments[1:]):
        prev_end = prev_addr + len(prev_data)
        if addr < prev_end:
            raise ValueError(
                f"PT_LOAD segments 0x{prev_addr:08x}..0x{prev_end:08x} and "
                f"0x{addr:08x}.. overlap; one would overwrite the other in flash"
            )
    if segments[0][0] != app_start:
        raise ValueError(
            f"image starts at 0x{segments[0][0]:08x}, but the {board} bootloader starts "
            f"applications at 0x{app_start:08x}; check --board and the Cargo features"
        )
    return segments


def build_uf2_blocks(segments: list[tuple[int, bytes]]) -> bytes:
    # Pack segments into 256-byte aligned blocks.
    pages: dict[int, bytearray] = {}
    for base_addr, data in segments:
        for i, byte in enumerate(data):
            addr = base_addr + i
            page_base = addr & ~(BLOCK_PAYLOAD_SIZE - 1)
            page = pages.setdefault(page_base, bytearray([0xFF] * BLOCK_PAYLOAD_SIZE))
            page[addr - page_base] = byte

    sorted_pages = sorted(pages.items())
    num_blocks = len(sorted_pages)
    out = bytearray()

    for block_no, (addr, payload) in enumerate(sorted_pages):
        header = struct.pack(
            "<IIIIIIII",
            UF2_MAGIC_START0,
            UF2_MAGIC_START1,
            UF2_FLAG_FAMILY_ID,
            addr,
            BLOCK_PAYLOAD_SIZE,
            block_no,
            num_blocks,
            NRF52840_FAMILY_ID,
        )
        padded_payload = bytes(payload) + bytes(476 - BLOCK_PAYLOAD_SIZE)
        footer = struct.pack("<I", UF2_MAGIC_END)
        block = header + padded_payload + footer
        assert len(block) == 512
        out.extend(block)

    return bytes(out)


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(prog=argv[0], description=__doc__.splitlines()[0])
    parser.add_argument("elf", type=pathlib.Path)
    parser.add_argument("uf2", type=pathlib.Path)
    parser.add_argument("--board", choices=APP_FLASH_START, default="nice-nano")
    args = parser.parse_args(argv[1:])
    uf2_path = args.uf2

    try:
        segments = parse_elf_load_segments(args.elf.read_bytes(), args.board)
    except ValueError as err:
        print(f"error: {args.elf}: {err}", file=sys.stderr)
        return 1
    uf2_bytes = build_uf2_blocks(segments)
    uf2_path.parent.mkdir(parents=True, exist_ok=True)
    uf2_path.write_bytes(uf2_bytes)

    total_payload = sum(len(data) for _, data in segments)
    num_blocks = len(uf2_bytes) // 512
    print(
        f"wrote {uf2_path} ({num_blocks} UF2 blocks, {total_payload} flash bytes, "
        f"range 0x{segments[0][0]:08x}..0x{segments[-1][0] + len(segments[-1][1]):08x})"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
