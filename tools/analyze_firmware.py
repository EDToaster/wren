#!/usr/bin/env python3
"""Size, RAM-bank, FPU and vector-table report for Wren nRF52840 firmware ELFs.

Usage:
    python3 tools/analyze_firmware.py ELF [ELF ...] [--json out.json] [--md out.md]
    python3 tools/analyze_firmware.py ELF --baseline baseline.json   # adds deltas

Uses llvm-size/llvm-nm/llvm-objdump from rustup's llvm-tools (or $LLVM_BIN,
or llvm-*/arm-none-eabi-* on PATH). Stdlib only.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import struct
import subprocess
import sys
from pathlib import Path

# Flash layout: stock Adafruit nRF52 UF2 bootloader (firmware/memory/*.x).
# The application base depends on the board and is read from the ELF.
APP_END = 0x000E_C000
RAM_START = 0x2000_0000
RAM_END = 0x2004_0000
STACK_RESERVE = 32 * 1024

# RAM[0..7] each own S0/S1 of 4 KB; RAM[8] owns S0..S5 of 32 KB.
RAM_SECTIONS = [
    (f"RAM{n}.S{s}", n, s, RAM_START + (n * 2 + s) * 0x1000, 0x1000)
    for n in range(8)
    for s in range(2)
] + [(f"RAM8.S{s}", 8, s, 0x2001_0000 + s * 0x8000, 0x8000) for s in range(6)]

# nRF52840 PS v1.7 5.2.1.1: ION_RAMON_EVENT 2.35 uA - ION_RAMOFF_EVENT 0.97 uA
# over 256 KB => ~5.39 nA per powered KB in System ON idle.
NA_PER_KB = (2.35 - 0.97) * 1000 / 256

NRF52840_IRQS = {
    0: "POWER_CLOCK", 1: "RADIO", 2: "UARTE0_UART0",
    3: "SPIM0_SPIS0_TWIM0_TWIS0_SPI0_TWI0", 4: "SPIM1_SPIS1_TWIM1_TWIS1_SPI1_TWI1",
    5: "NFCT", 6: "GPIOTE", 7: "SAADC", 8: "TIMER0", 9: "TIMER1", 10: "TIMER2",
    11: "RTC0", 12: "TEMP", 13: "RNG", 14: "ECB", 15: "CCM_AAR", 16: "WDT",
    17: "RTC1", 18: "QDEC", 19: "COMP_LPCOMP", 20: "SWI0_EGU0", 21: "SWI1_EGU1",
    22: "SWI2_EGU2", 23: "SWI3_EGU3", 24: "SWI4_EGU4", 25: "SWI5_EGU5",
    26: "TIMER3", 27: "TIMER4", 28: "PWM0", 29: "PDM", 32: "MWU", 33: "PWM1",
    34: "PWM2", 35: "SPIM2_SPIS2_SPI2", 36: "RTC2", 37: "I2S", 38: "FPU",
    39: "USBD", 40: "UARTE1", 41: "QSPI", 42: "CRYPTOCELL", 45: "PWM3", 47: "SPIM3",
}
CORE_EXCEPTIONS = ["_stack_start", "Reset", "NonMaskableInt", "HardFault",
                   "MemoryManagement", "BusFault", "UsageFault", None,
                   None, None, None, "SVCall", "DebugMonitor", None, "PendSV", "SysTick"]

# VFP data movement / control: harmless for Errata 87 (no FPSCR exception flags).
FP_MOVE = re.compile(r"^v(push|pop|ldr|str|ldm\w*|stm\w*|mov|mrs|msr)(\.|$)")
# FP arithmetic / conversion: can raise FPSCR cumulative exception flags.
FP_ARITH = re.compile(
    r"^v(add|sub|mul|nmul|div|sqrt|abs|neg|fma|fms|fnma|fnms|mla|mls|nmla|nmls|"
    r"cvt\w*|cmp|cmpe|rint\w|sel\w*|maxnm|minnm)(\.|$)"
)


def find_tool(name: str) -> str:
    candidates = []
    if os.environ.get("LLVM_BIN"):
        candidates.append(Path(os.environ["LLVM_BIN"]) / f"llvm-{name}")
    try:
        sysroot = subprocess.run(["rustc", "--print", "sysroot"], capture_output=True,
                                 text=True, check=True).stdout.strip()
        host = re.search(r"host: (\S+)", subprocess.run(
            ["rustc", "-vV"], capture_output=True, text=True, check=True).stdout).group(1)
        candidates.append(Path(sysroot) / "lib/rustlib" / host / "bin" / f"llvm-{name}")
    except (OSError, subprocess.CalledProcessError, AttributeError):
        pass
    # rustc may not be on PATH (e.g. a non-login shell); rustup's llvm-tools
    # are still the preferred disassembler.
    candidates += sorted(Path.home().glob(f".rustup/toolchains/*/lib/rustlib/*/bin/llvm-{name}"))
    for c in candidates:
        if c.is_file():
            return str(c)
    for alt in (f"llvm-{name}", f"arm-none-eabi-{name}"):
        if shutil.which(alt):
            return shutil.which(alt)
    sys.exit(f"error: llvm-{name} not found (rustup component add llvm-tools-preview)")


def run(tool: str, *args: str) -> str:
    return subprocess.run([find_tool(tool), *args], capture_output=True, text=True,
                          check=True).stdout


class Elf32:
    """Minimal little-endian ELF32 section reader (vector table bytes only)."""

    def __init__(self, path: Path):
        self.data = path.read_bytes()
        if self.data[:4] != b"\x7fELF" or self.data[4] != 1:
            sys.exit(f"error: {path} is not an ELF32 file")
        shoff, = struct.unpack_from("<I", self.data, 0x20)
        shentsize, shnum, shstrndx = struct.unpack_from("<HHH", self.data, 0x2E)
        hdrs = [struct.unpack_from("<IIIIIIIIII", self.data, shoff + i * shentsize)
                for i in range(shnum)]
        strtab = hdrs[shstrndx]
        self.sections = {}
        for h in hdrs:
            off = strtab[4] + h[0]
            name = self.data[off:self.data.index(b"\0", off)].decode()
            self.sections[name] = {"type": h[1], "flags": h[2], "addr": h[3],
                                   "offset": h[4], "size": h[5]}

    def section_bytes(self, name: str) -> bytes:
        s = self.sections[name]
        return self.data[s["offset"]:s["offset"] + s["size"]]


def symbols(elf: Path) -> list[dict]:
    out = []
    for line in run("nm", "-S", "-C", "--size-sort", str(elf)).splitlines():
        parts = line.split(None, 3)
        if len(parts) == 4:
            out.append({"addr": int(parts[0], 16), "size": int(parts[1], 16),
                        "type": parts[2], "name": parts[3]})
    return out


def addr_symbols(elf: Path) -> dict[str, int]:
    syms = {}
    for line in run("nm", str(elf)).splitlines():
        parts = line.split()
        if len(parts) == 3:
            syms[parts[2]] = int(parts[0], 16)
    return syms


def section_table(elf: Path) -> str:
    # GNU and LLVM objdump both print "Idx Name Size VMA LMA Type/flags".
    return run("objdump", "-h", str(elf))


def parse_objdump_h(text: str) -> list[dict]:
    rows = []
    for line in text.splitlines():
        m = re.match(r"\s*(\d+)\s+(\S+)\s+([0-9a-f]{8})\s+([0-9a-f]{8})\s+([0-9a-f]{8})?\s*(.*)$",
                     line)
        if m:
            rows.append({"name": m.group(2), "size": int(m.group(3), 16),
                         "vma": int(m.group(4), 16),
                         "lma": int(m.group(5), 16) if m.group(5) else int(m.group(4), 16),
                         "flags": m.group(6)})
    return rows


PUSH = re.compile(r"^\s*[0-9a-f]+:\s+(?:push(?:\.w)?|stmdb(?:\.w)?\s+sp!,)\s*\{([^}]*)\}")
VPUSH = re.compile(r"^\s*[0-9a-f]+:\s+vpush(?:\.\d+)?\s+\{([^}]*)\}")
SUBSP = re.compile(r"^\s*[0-9a-f]+:\s+sub(?:\.w|w)?\s+sp,\s*(?:sp,\s*)?#(0x[0-9a-f]+|\d+)")
DYNSP = re.compile(r"^\s*[0-9a-f]+:\s+(?:sub(?:\.w)?\s+sp,\s*(?:sp,\s*)?r\d+|mov\s+sp,\s*r\d+)")
# LLVM prints branch targets as "0x5dc28 <sym>", GNU as "5dc28 <sym>".
CALL = re.compile(r"^\s*[0-9a-f]+:\s+(bl|blx|b|b\.w)\s+(?:0x)?([0-9a-f]+)\s+<([^>+]+)>")
ICALL = re.compile(r"^\s*[0-9a-f]+:\s+blx\s+r\d+")
EXC_FRAME_FP = 104  # exception entry with lazily-stacked FP context (26 words)


def reg_bytes(regs: str) -> int:
    n = 0
    for part in regs.split(","):
        part = part.strip()
        if "-" in part:
            a, b = (int(x.strip()[1:]) for x in part.split("-"))
            n += (b - a + 1) * (8 if part.startswith("d") else 4)
        elif part:
            n += 8 if part.startswith("d") else 4
    return n


STACK_METHOD = ("static lower-bound call-graph estimate, not a formal proof: direct "
                "calls only; indirect calls, recursion depth and dynamic stack "
                "allocation are not bounded")


def stack_estimate(disasm: str, roots: dict[str, int]) -> dict:
    frames, calls, dyn, icalls, starts = {}, {}, set(), set(), {}
    cur = None
    insn = 0
    for line in disasm.splitlines():
        m = re.match(r"^([0-9a-f]+) <(.+)>:$", line)
        if m:
            insn = 0
            cur = m.group(2)
            starts[int(m.group(1), 16)] = cur
            frames.setdefault(cur, [0, 0])
            calls.setdefault(cur, set())
            continue
        if cur is None:
            continue
        insn += 1
        if (m := PUSH.match(line)) or (m := VPUSH.match(line)):
            frames[cur][0] += reg_bytes(m.group(1))
        elif m := SUBSP.match(line):
            # Large frames are allocated by consecutive prologue subs.
            if insn <= 12:
                frames[cur][1] += int(m.group(1), 0)
            else:
                frames[cur][1] = max(frames[cur][1], int(m.group(1), 0))
        elif DYNSP.match(line):
            dyn.add(cur)
        elif ICALL.match(line):
            icalls.add(cur)
        elif m := CALL.match(line):
            calls[cur].add((m.group(1), int(m.group(2), 16)))
    # A `b` to a function's own entry is a loop and needs no stack, but a
    # direct `bl`/`blx` to it is recursion of unknown depth: it is recorded
    # in `recursive`, never dropped silently. Its edge is left out of the
    # graph only so the walk terminates, so the estimate counts one frame.
    graph = {f: {starts[a] for op, a in cs if a in starts and starts[a] != f}
             for f, cs in calls.items()}
    size = {f: sum(v) for f, v in frames.items()}
    memo: dict[str, tuple[int, list[str]]] = {}
    cyclic: set[str] = {f for f, cs in calls.items()
                        if any(op in ("bl", "blx") and starts.get(a) == f for op, a in cs)}

    def depth(f: str, stack: set[str]) -> tuple[int, list[str]]:
        if f in memo:
            return memo[f]
        if f in stack:
            cyclic.add(f)
            return 0, [f + " (recursion)"]
        stack.add(f)
        best = (0, [])
        for g in graph.get(f, ()):
            d = depth(g, stack)
            if d[0] > best[0]:
                best = d
        stack.discard(f)
        memo[f] = (size.get(f, 0) + best[0], [f] + best[1])
        return memo[f]

    sys.setrecursionlimit(100000)
    out = {}
    # Embassy polls tasks through a function pointer in the task header:
    # add each TaskStorage::poll as an extra thread-mode root.
    for addr, name in starts.items():
        if "TaskStorage" in name and ("4poll" in name or "::poll" in name):
            roots = {**roots, f"task:{addr:#x}": addr}
    for label, addr in roots.items():
        fn = starts.get(addr)
        if fn in size:
            d, path = depth(fn, set())
            out[label] = {"bytes": d, "path": [f"{p[:90]} [{size.get(p, 0)}]" for p in path[:12]]}
    return {"method": STACK_METHOD,
            "roots": out, "dynamic_sp_functions": sorted(dyn)[:10],
            "indirect_call_functions": len(icalls), "recursive": sorted(cyclic)[:10], "recursive_count": len(cyclic),
            "largest_frames": [{"fn": f[:100], "bytes": b} for f, b in
                               sorted(size.items(), key=lambda kv: -kv[1])[:8]]}


# The Adafruit nRF52 bootloader keeps its double-reset magic at 0x20007F7C;
# the firmware never powers down RAM below this address.
BOOTLOADER_RAM_END = 0x2000_8000


def ram_plan(static_end: int, stack_bottom: int) -> tuple[list[dict], int, dict]:
    sections, off_bytes, powerclr = [], 0, {}
    static_end = max(static_end, BOOTLOADER_RAM_END)
    for name, n, s, start, size in RAM_SECTIONS:
        end = start + size
        if end <= static_end:
            state = "static"
        elif start >= stack_bottom:
            state = "stack"
        elif start >= static_end and end <= stack_bottom:
            state = "untouched"
            off_bytes += size
            powerclr[n] = powerclr.get(n, 0) | (1 << s)
        else:
            state = "static+gap" if start < static_end else "gap+stack"
        sections.append({"name": name, "ram": n, "section": s, "start": hex(start),
                         "size": size, "state": state})
    return sections, off_bytes, powerclr


def analyze(elf: Path, stack_reserve: int = STACK_RESERVE) -> dict:
    img = Elf32(elf)
    syms = symbols(elf)
    addrs = addr_symbols(elf)

    # Flash: every SHT_PROGBITS alloc section's load image inside the app slot.
    app_start = img.sections[".vector_table"]["addr"]
    flash_end = app_start
    flash_parts = {}
    for row in parse_objdump_h(section_table(elf)):
        sec = img.sections.get(row["name"])
        if not sec or row["size"] == 0 or not (sec["flags"] & 0x2) or sec["type"] != 1:
            continue
        if app_start <= row["lma"] < APP_END:
            flash_parts[row["name"]] = row["size"]
            flash_end = max(flash_end, row["lma"] + row["size"])
    flash_used = flash_end - app_start
    flash_budget = APP_END - app_start

    ebss = addrs.get("__ebss")
    static_end = addrs.get("__euninit", ebss)  # .uninit follows .bss
    stack_top = addrs.get("_stack_start", RAM_END)
    stack_bottom = stack_top - stack_reserve
    heap = any(n in addrs for n in ("__rust_alloc", "__rust_alloc_error_handler"))

    sections, off_bytes, powerclr = ram_plan(static_end, stack_bottom)

    # FPU audit.
    fp_move, fp_arith, fp_arith_by_fn, fp_move_by_fn = 0, {}, {}, {}
    current = None
    disasm = run("objdump", "-d", "--no-show-raw-insn", str(elf))
    for line in disasm.splitlines():
        m = re.match(r"^[0-9a-f]+ <(.+)>:$", line)
        if m:
            current = m.group(1)
            continue
        m = re.match(r"^\s*[0-9a-f]+:\s+(v\S+)", line)
        if not m:
            continue
        mnem = m.group(1)
        if FP_ARITH.match(mnem):
            base = mnem.split(".")[0]
            fp_arith[base] = fp_arith.get(base, 0) + 1
            fp_arith_by_fn[current] = fp_arith_by_fn.get(current, 0) + 1
        elif FP_MOVE.match(mnem):
            fp_move += 1
            fp_move_by_fn[current] = fp_move_by_fn.get(current, 0) + 1

    # Vector table: 16 core entries + 48 nRF52840 IRQs.
    vt = img.section_bytes(".vector_table")
    words = struct.unpack_from(f"<{len(vt) // 4}I", vt)
    by_addr: dict[int, list[str]] = {}
    for name, a in addrs.items():
        by_addr.setdefault(a, []).append(name)
    default = addrs.get("DefaultHandler")
    active, defaulted = [], []
    for i, w in enumerate(words[16:]):
        if i not in NRF52840_IRQS:
            continue
        target = w & ~1
        irq = NRF52840_IRQS[i]
        if target == default or w == 0:
            defaulted.append(irq)
        else:
            names = [x for x in by_addr.get(target, []) if not x.startswith("$")]
            active.append({"irq": i, "name": irq, "handler": hex(target),
                           "symbols": sorted(names)[:3]})
    core = {}
    for i, label in enumerate(CORE_EXCEPTIONS):
        if label and i < len(words) and i > 0:
            core[label] = "DefaultHandler" if (words[i] & ~1) == default else \
                next((x for x in by_addr.get(words[i] & ~1, []) if not x.startswith("$")),
                     hex(words[i]))

    isr_roots = {f"irq:{a['name']}": int(a["handler"], 16) for a in active}
    st = stack_estimate(disasm, {"thread:Reset": words[1] & ~1, **isr_roots})
    task_depths = [v["bytes"] for k, v in st["roots"].items() if k.startswith("task:")]
    thread = st["roots"].get("thread:Reset", {}).get("bytes", 0) + max(task_depths, default=0)
    isr_depths = sorted((v["bytes"] for k, v in st["roots"].items() if k.startswith("irq:")),
                        reverse=True)
    # Up to three nested priority levels (thread < P6 app < P4 MPSL low < P0 MPSL high).
    st["thread_bytes"] = thread
    st["max_isr_bytes"] = isr_depths[0] if isr_depths else 0
    st["worst_case_bytes"] = thread + sum(isr_depths[:3]) + EXC_FRAME_FP * min(3, len(isr_depths))
    st["fits_reserve"] = st["worst_case_bytes"] <= stack_reserve
    # Policy: at least 1.5x the static worst case, rounded up to a 4 KiB
    # boundary. The call graph misses indirect calls, hence the margin.
    st["recommended_reserve"] = max(-(-int(st["worst_case_bytes"] * 1.5) // 4096) * 4096,
                                    stack_reserve)
    _, safe_off, safe_clr = ram_plan(static_end, stack_top - st["recommended_reserve"])
    st["safe_plan"] = {"reserve": st["recommended_reserve"], "untouched_bytes": safe_off,
                       "powerclr_masks": {f"RAM{k}": hex(v) for k, v in sorted(safe_clr.items())},
                       "est_uA_saved": round(safe_off / 1024 * NA_PER_KB / 1000, 3)}

    ram_syms = [x for x in syms if x["type"] in "bBdD" and RAM_START <= x["addr"] < RAM_END]
    flash_syms = [x for x in syms if x["type"] in "tTrR" and app_start <= x["addr"] < APP_END]
    top = lambda lst: [{"name": x["name"][:120], "size": x["size"], "addr": hex(x["addr"])}
                       for x in sorted(lst, key=lambda x: -x["size"])[:10]]

    return {
        "elf": str(elf),
        "flash": {"used": flash_used, "budget": flash_budget,
                  "headroom": flash_budget - flash_used,
                  "pct": round(100 * flash_used / flash_budget, 2), "sections": flash_parts},
        "ram": {"static_used": static_end - RAM_START, "ebss": hex(ebss),
                "static_end": hex(static_end), "data": img.sections[".data"]["size"],
                "bss": img.sections[".bss"]["size"],
                "uninit": img.sections.get(".uninit", {}).get("size", 0),
                "stack_top": hex(stack_top), "stack_reserve": stack_reserve,
                "heap_allocator": heap,
                "gap_bytes": stack_bottom - static_end},
        "ram_power": {"untouched_bytes": off_bytes,
                      "untouched": [s["name"] for s in sections if s["state"] == "untouched"],
                      "powerclr_masks": {f"RAM{k}": hex(v) for k, v in sorted(powerclr.items())},
                      "est_uA_saved": round(off_bytes / 1024 * NA_PER_KB / 1000, 3),
                      "sections": sections},
        "fpu": {"move_ctrl_insns": fp_move, "arith_insns": sum(fp_arith.values()),
                "arith_by_mnemonic": fp_arith,
                "arith_by_function": dict(sorted(fp_arith_by_fn.items(),
                                                 key=lambda kv: -kv[1])[:10]),
                "move_by_function": dict(sorted(fp_move_by_fn.items(),
                                                key=lambda kv: -kv[1])[:10]),
                "errata87_ok": not fp_arith},
        "vectors": {"active": active, "default_count": len(defaulted),
                    "default": defaulted, "core": core},
        "stack": st,
        "top_ram": top(ram_syms),
        "top_flash": top(flash_syms),
    }


def delta(cur: int, base: int | None) -> str:
    if base is None:
        return ""
    d = cur - base
    return f" ({'+' if d >= 0 else ''}{d})"


def markdown(reports: list[dict], baseline: dict[str, dict]) -> str:
    out = ["# Firmware analysis", "",
           "| ELF | Flash used | Headroom | Static RAM | Gap | RAM off @reserve | µA saved | Stack lower bound | Safe RAM off | Safe µA | FP arith | IRQs |",
           "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|"]
    for r in reports:
        b = baseline.get(Path(r["elf"]).name)
        g = lambda path, rr: rr[path[0]][path[1]]
        bf = (lambda p: g(p, b)) if b else (lambda p: None)
        out.append(
            f"| {Path(r['elf']).name} | {r['flash']['used']}{delta(r['flash']['used'], bf(('flash', 'used')))}"
            f" ({r['flash']['pct']}%) | {r['flash']['headroom']} | "
            f"{r['ram']['static_used']}{delta(r['ram']['static_used'], bf(('ram', 'static_used')))} | "
            f"{r['ram']['gap_bytes']} | {r['ram_power']['untouched_bytes'] // 1024} KB | "
            f"{r['ram_power']['est_uA_saved']} | {r['stack']['worst_case_bytes']} | "
            f"{r['stack']['safe_plan']['untouched_bytes'] // 1024} KB | {r['stack']['safe_plan']['est_uA_saved']} | {r['fpu']['arith_insns']} | "
            f"{len(r['vectors']['active'])}/{len(r['vectors']['active']) + r['vectors']['default_count']} |")
    for r in reports:
        name = Path(r["elf"]).name
        out += ["", f"## {name}", "",
                f"- Flash: {r['flash']['used']} / {r['flash']['budget']} B "
                f"({r['flash']['pct']}%), headroom {r['flash']['headroom']} B; "
                + ", ".join(f"{k} {v}" for k, v in r["flash"]["sections"].items()),
                f"- RAM: static {r['ram']['static_used']} B (.data {r['ram']['data']}, "
                f".bss {r['ram']['bss']}, .uninit {r['ram']['uninit']}), end {r['ram']['static_end']}, "
                f"stack reserve {r['ram']['stack_reserve']} B below {r['ram']['stack_top']}, "
                f"heap allocator: {r['ram']['heap_allocator']}",
                f"- RAM power-down candidates: {', '.join(r['ram_power']['untouched']) or 'none'} "
                f"= {r['ram_power']['untouched_bytes']} B, est. {r['ram_power']['est_uA_saved']} µA; "
                f"POWERCLR masks {r['ram_power']['powerclr_masks']}",
                f"- FPU: {r['fpu']['move_ctrl_insns']} move/ctrl, {r['fpu']['arith_insns']} arithmetic "
                f"{r['fpu']['arith_by_mnemonic'] or ''} -> Errata 87 "
                f"{'OK' if r['fpu']['errata87_ok'] else 'AT RISK: ' + str(r['fpu']['arith_by_function'])}"
                f"; FP-register users: {', '.join(k[:40] for k in r['fpu']['move_by_function']) or 'none'}",
                f"- Stack ({r['stack']['method']}): thread {r['stack']['thread_bytes']} B, "
                f"deepest ISR {r['stack']['max_isr_bytes']} B, worst case {r['stack']['worst_case_bytes']} B vs "
                f"reserve {r['ram']['stack_reserve']} B -> {'OK' if r['stack']['fits_reserve'] else 'EXCEEDS RESERVE'}; "
                f"recursion: {r['stack']['recursive'] or 'none'}",
                f"- Stack-safe RAM plan: reserve {r['stack']['safe_plan']['reserve']} B -> "
                f"{r['stack']['safe_plan']['untouched_bytes'] // 1024} KB off, est. "
                f"{r['stack']['safe_plan']['est_uA_saved']} µA, POWERCLR {r['stack']['safe_plan']['powerclr_masks']}",
                "- Deepest task path: " + " -> ".join(max(
                    (v for k, v in r["stack"]["roots"].items() if k.startswith("task:")),
                    key=lambda v: v["bytes"], default={"path": []})["path"][:8]),
                "- Active IRQs: " + ", ".join(f"{a['irq']}:{a['name']}" for a in r["vectors"]["active"]),
                "", "| Top RAM symbol | Bytes |", "|---|---:|"]
        out += [f"| `{s['name']}` | {s['size']} |" for s in r["top_ram"]]
        out += ["", "| Top Flash symbol | Bytes |", "|---|---:|"]
        out += [f"| `{s['name']}` | {s['size']} |" for s in r["top_flash"]]
    return "\n".join(out) + "\n"


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("elfs", nargs="+", type=Path)
    ap.add_argument("--json", type=Path, help="write JSON report")
    ap.add_argument("--md", type=Path, help="write Markdown report (default: stdout)")
    ap.add_argument("--baseline", type=Path, help="earlier --json output for deltas")
    ap.add_argument("--stack-reserve", type=int, default=STACK_RESERVE)
    args = ap.parse_args()
    reports = [analyze(e, args.stack_reserve) for e in args.elfs]
    baseline = {}
    if args.baseline:
        baseline = {Path(r["elf"]).name: r for r in json.loads(args.baseline.read_text())}
    md = markdown(reports, baseline)
    if args.json:
        args.json.write_text(json.dumps(reports, indent=2) + "\n")
    if args.md:
        args.md.write_text(md)
    else:
        sys.stdout.write(md)


if __name__ == "__main__":
    main()
