# Wren

Battery-first split wireless keyboard firmware written in Rust on [Embassy](https://embassy.dev/), with on-the-fly dynamic keymap, behavior, and power-policy configuration via the [desktop or web configurator](web/README.md).

## Goals

1. **Aggressive power management:** Tickless async Embassy runtime, interrupt-driven zero-poll idle matrix scanning, tiered BLE 5.3 Connection Subrating on the split link, per-link dynamic TX power, bounded scan/advertising backoff, and coordinated System OFF deep sleep between halves.
2. **Dynamic keymaps and behaviors:** Runtime-editable layers, named hold-tap profiles (`tapping_term_ms`, `quick_tap_ms`, `require_prior_idle_ms`, flavor, bilateral hand masks), combos, and live power-management settings over a compact `postcard` RPC protocol on both USB Raw HID (WebHID) and BLE GATT (WebBluetooth), persisted atomically to internal flash.
3. **Dongleless-first, dongle-ready:** Targets dongleless BLE + wired USB dual-mode split boards first, with a decoupled central/peripheral/host architecture so a dedicated USB dongle compiles from the same central engine.

## Initial Hardware Target

- **Corne (6-column, 42-key)** on `nice!nano v2` / nRF52840 clones (no LEDs, no displays).
- Drop-in UF2 flashing over the stock Adafruit nRF52 UF2 bootloader (`0x00026000` app base, `0x000EC000..0x000F4000` persistent flash partition, `0x000F4000` bootloader).
- `--features xiao-ble` build for a half on a Seeed Studio XIAO nRF52840, wired as in the Dactyl Cygnus 3x6 (`0x00027000` app base). It pairs with a nice!nano half; see the [wiring](docs/architecture.md#hardware-map-xiao-nrf52840-dactyl-cygnus-3x6).
- Optional `--features rc-clock` build using the nRF52840 internal 32.768 kHz LFRC oscillator for clone boards with missing or faulty external crystals.

## Repository Layout

- `crates/wren-protocol`: `no_std` shared wire schema (HID keycodes, actions, hold-tap profiles, combos, power policy, split PDUs, RPC requests/responses, chunked transport framing, BLE UUIDs).
- `crates/wren-core`: `no_std` hardware-independent keyboard engine (mutable dynamic config, bilateral hold-tap & combo resolver, eager-press/deferred-release debouncer, tiered power state machine, default Corne keymap).
- `firmware`: Embassy nRF52840 firmware (`corne_left` central and `corne_right` peripheral binaries, XTAL and `rc-clock` variants, optional `dongle` mode).
- `web`: [React configurator](web/README.md) for Tauri desktop (native HID and BLE), browsers (WebHID / Web Bluetooth) and offline demo mode.
- `tools/elf2uf2.py`: Zero-dependency ELF-to-UF2 converter with flash partition bounds checking.
- [`tools/wren-sim`](tools/wren-sim/README.md): Deterministic host-only BLE latency and 24-hour battery model, with source data, trace assumptions and limitations.
- `docs/architecture.md` and `docs/protocol.md`: System architecture and byte-level wire specification.
- [`docs/dongle`](docs/dongle/README.md): Touch-screen dongle on a XIAO nRF52840 (`--features screen`), with wiring and flashing steps. First hardware tests under way.

## Quick Start

### Run host tests and lints

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

### Build Corne firmware & UF2 images

On Debian/Ubuntu, install the ARM bare-metal headers and `libclang` required by `nrf-mpsl-sys` / `nrf-sdc-sys`:

```bash
sudo apt-get install -y libclang-dev gcc-arm-none-eabi libnewlib-arm-none-eabi
```

```bash
cd firmware

# Standard XTAL builds (run from firmware/ so Cargo picks up firmware/.cargo/config.toml)
cargo build --release --bin corne_left
cargo build --release --bin corne_right

# Internal RC clock builds (for clones with faulty 32.768 kHz XTAL)
cargo build --release --features rc-clock --bin corne_left
cargo build --release --features rc-clock --bin corne_right

# XIAO nRF52840 half (convert with: elf2uf2.py --board xiao-ble)
cargo build --release --features xiao-ble --bin corne_left

# Optional dongle topology (central for USB and four Bluetooth computers + left & right BLE satellites)
cargo build --release --features dongle --bin corne_left
cargo build --release --features left-satellite --bin corne_right

# XIAO dongle with a touch screen; see docs/dongle/README.md
cargo build --release --features screen --bin corne_left

# Maintenance UF2 to clear split-only bonds while keeping host profiles & keymap
cargo build --release --features split-recovery --bin forget_split_bonds

# Convert an ELF to UF2 for drag-and-drop flashing
python3 ../tools/elf2uf2.py target/thumbv7em-none-eabihf/release/corne_left ../dist/corne_left.uf2
```

See `firmware/BRINGUP.md` for the physical hardware bring-up checklist before first flash.

### Run the Web Configurator

```bash
cd web
npm install
npm test
npm run dev
```
