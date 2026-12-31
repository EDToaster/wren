# Working in `wren`

Wren is a greenfield Rust (Embassy) wireless split keyboard firmware + WebHID/WebBLE configurator monorepo. Do not vendor or fork RMK or ZMK.

## Workspace Boundaries

- `crates/wren-protocol`: `no_std` wire types, constants, UUIDs, framing, and `postcard` serialization. Keep zero hardware dependencies and preserve byte-for-byte parity with `web/src/protocol` and `docs/protocol.md`.
- `crates/wren-core`: `no_std` pure keyboard engine (dynamic config, bilateral hold-tap/layer/combo resolver, debouncer, tiered power state machine, default Corne layout). Every behavior change should be covered by deterministic host unit tests.
- `firmware`: Embassy nRF52840 (`thumbv7em-none-eabihf`) binaries (`corne_left`, `corne_right`). Keep flash layout strictly aligned with the stock Adafruit nRF52 UF2 bootloader (`FLASH` at `0x00026000` len `0x000C6000` on the nice!nano, `0x00027000` len `0x000C5000` with `--features xiao-ble`, `sequential-storage` at `0x000EC000..0x000F4000`, bootloader at `0x000F4000`). Always test both default XTAL and `--features rc-clock` builds.
- `web`: Vite + React + TypeScript WebHID / WebBluetooth configurator. Keep a working `MockTransport` so UI flows and tests run without attached hardware.

## Verification Commands

- Host crates: `cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings`
- `no_std` target check: `cargo check --workspace --exclude wren-ui-sim --target thumbv7em-none-eabihf`
- Firmware builds (from `firmware/`, so its `.cargo/config.toml` target applies): `cd firmware && cargo build --release --bins` and with `--features rc-clock`
- UF2 conversion + bounds check: `python3 tools/elf2uf2.py <elf> <out.uf2>`
- Web configurator: `cd web && npm test && npm run build`

## Conventions

- Keep `wren-protocol` and `wren-core` strictly `no_std` and allocation-free (`heapless`, fixed-capacity tables).
- Update `docs/protocol.md` whenever any RPC opcode, struct field, enum discriminant, or BLE UUID changes.
- Preserve battery discipline in `firmware`: no periodic polling timers while idle; always await interrupts or long one-shot deadlines so the Embassy executor enters `WFE` sleep.
