#!/usr/bin/env python3
"""Unit tests for tools/elf2uf2.py: python3 -m unittest tools/test_elf2uf2.py"""

from __future__ import annotations

import pathlib
import struct
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))

import elf2uf2  # noqa: E402

NICE_NANO_BASE = elf2uf2.APP_FLASH_START["nice-nano"]


def make_elf(segments: list[tuple[int, bytes]], machine: int = elf2uf2.EM_ARM) -> bytes:
    """A minimal 32-bit little-endian ELF with one PT_LOAD per `(paddr, data)`."""
    phoff = elf2uf2.ELF_HEADER_SIZE
    phentsize = elf2uf2.PROGRAM_HEADER_SIZE
    data_off = phoff + phentsize * len(segments)
    header = bytearray(elf2uf2.ELF_HEADER_SIZE)
    header[:4] = b"\x7fELF"
    header[4], header[5], header[6] = 1, 1, 1
    struct.pack_into("<HHI", header, 16, 2, machine, 1)
    struct.pack_into("<IIIHHH", header, 28, phoff, 0, 0, elf2uf2.ELF_HEADER_SIZE, phentsize, len(segments))
    program_headers = bytearray()
    body = bytearray()
    for paddr, data in segments:
        program_headers += struct.pack(
            "<IIIIIIII", elf2uf2.PT_LOAD, data_off + len(body), paddr, paddr, len(data), len(data), 5, 4
        )
        body += data
    return bytes(header + program_headers + body)


def parse_uf2(uf2: bytes) -> dict[int, bytes]:
    blocks = {}
    for i in range(0, len(uf2), 512):
        block = uf2[i : i + 512]
        magic0, magic1, flags, addr, size, block_no, num_blocks, family = struct.unpack_from("<IIIIIIII", block)
        assert (magic0, magic1) == (elf2uf2.UF2_MAGIC_START0, elf2uf2.UF2_MAGIC_START1)
        assert struct.unpack_from("<I", block, 508)[0] == elf2uf2.UF2_MAGIC_END
        assert flags == elf2uf2.UF2_FLAG_FAMILY_ID and family == elf2uf2.NRF52840_FAMILY_ID
        assert block_no == i // 512 and num_blocks == len(uf2) // 512
        blocks[addr] = block[32 : 32 + size]
    return blocks


class ParseTests(unittest.TestCase):
    def test_valid_image_converts_byte_for_byte(self) -> None:
        text = bytes(range(256)) * 2 + b"\xaa" * 10
        data = b"\x55" * 20
        elf = make_elf([(NICE_NANO_BASE, text), (NICE_NANO_BASE + len(text), data)])
        segments = elf2uf2.parse_elf_load_segments(elf, "nice-nano")
        self.assertEqual(segments, [(NICE_NANO_BASE, text), (NICE_NANO_BASE + len(text), data)])

        blocks = parse_uf2(elf2uf2.build_uf2_blocks(segments))
        self.assertEqual(sorted(blocks), [NICE_NANO_BASE, NICE_NANO_BASE + 256, NICE_NANO_BASE + 512])
        image = b"".join(blocks[addr] for addr in sorted(blocks))
        self.assertEqual(image[: len(text) + len(data)], text + data)
        self.assertEqual(set(image[len(text) + len(data) :]), {0xFF})

    def test_main_writes_uf2(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            elf_path = pathlib.Path(tmp) / "fw.elf"
            uf2_path = pathlib.Path(tmp) / "out" / "fw.uf2"
            elf_path.write_bytes(make_elf([(NICE_NANO_BASE, b"\x01" * 300)]))
            self.assertEqual(elf2uf2.main(["elf2uf2.py", str(elf_path), str(uf2_path)]), 0)
            self.assertEqual(len(uf2_path.read_bytes()), 2 * 512)

    def test_truncated_elf_header(self) -> None:
        elf = make_elf([(NICE_NANO_BASE, b"\x01" * 16)])
        with self.assertRaisesRegex(ValueError, "truncated ELF header"):
            elf2uf2.parse_elf_load_segments(elf[:40], "nice-nano")

    def test_truncated_program_headers(self) -> None:
        elf = make_elf([(NICE_NANO_BASE, b"\x01" * 16), (NICE_NANO_BASE + 16, b"\x02" * 16)])
        cut = elf2uf2.ELF_HEADER_SIZE + elf2uf2.PROGRAM_HEADER_SIZE + 8
        with self.assertRaisesRegex(ValueError, "program headers .* run past the end"):
            elf2uf2.parse_elf_load_segments(elf[:cut], "nice-nano")

    def test_segment_data_out_of_bounds(self) -> None:
        elf = make_elf([(NICE_NANO_BASE, b"\x01" * 64)])
        with self.assertRaisesRegex(ValueError, "PT_LOAD segment 0 .* runs past the end"):
            elf2uf2.parse_elf_load_segments(elf[:-1], "nice-nano")

    def test_overlapping_segments(self) -> None:
        elf = make_elf([(NICE_NANO_BASE, b"\x01" * 64), (NICE_NANO_BASE + 32, b"\x02" * 64)])
        with self.assertRaisesRegex(ValueError, "overlap"):
            elf2uf2.parse_elf_load_segments(elf, "nice-nano")

    def test_adjacent_segments_are_not_overlapping(self) -> None:
        elf = make_elf([(NICE_NANO_BASE, b"\x01" * 64), (NICE_NANO_BASE + 64, b"\x02" * 64)])
        self.assertEqual(len(elf2uf2.parse_elf_load_segments(elf, "nice-nano")), 2)

    def test_segment_outside_app_flash(self) -> None:
        elf = make_elf([(NICE_NANO_BASE, b"\x01" * 16), (elf2uf2.APP_FLASH_END - 8, b"\x02" * 16)])
        with self.assertRaisesRegex(ValueError, "falls outside safe nice-nano app flash"):
            elf2uf2.parse_elf_load_segments(elf, "nice-nano")

    def test_wrong_board_base(self) -> None:
        elf = make_elf([(elf2uf2.APP_FLASH_START["xiao-ble"], b"\x01" * 16)])
        with self.assertRaisesRegex(ValueError, "check --board"):
            elf2uf2.parse_elf_load_segments(elf, "nice-nano")

    def test_not_arm(self) -> None:
        elf = make_elf([(NICE_NANO_BASE, b"\x01" * 16)], machine=3)
        with self.assertRaisesRegex(ValueError, "ARM ELF"):
            elf2uf2.parse_elf_load_segments(elf, "nice-nano")

    def test_not_elf(self) -> None:
        with self.assertRaisesRegex(ValueError, "not an ELF"):
            elf2uf2.parse_elf_load_segments(b"MZ\x00\x00" * 20, "nice-nano")


if __name__ == "__main__":
    unittest.main()
