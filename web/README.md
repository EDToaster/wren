# Wren configurator

Vite + React + TypeScript configurator for the Wren firmware on a 42-key Corne. The desktop app uses native HID and Bluetooth. The web app uses WebHID and Web Bluetooth. Both share the same editor, protocol, wire inspector and offline demo keyboard.

## Desktop

From `web/`, install Node 22+, Rust stable and the [Tauri system prerequisites](https://v2.tauri.app/start/prerequisites/). On Linux you also need the libudev and D-Bus development packages (Ubuntu: `libudev-dev libdbus-1-dev`) and BlueZ for Bluetooth.

```sh
rustup target add wasm32-unknown-unknown
npm ci
npm run desktop:dev       # local development with hot reload
npm run desktop:build     # src-tauri/target/release/wren-configurator[.exe]
npm run desktop:bundle    # native bundles in src-tauri/target/release/bundle/
```

The release app embeds the UI and fonts. No browser, local server, custom driver or firmware change is required. Choose **USB / Bluetooth** for the left half over USB or paired Bluetooth HID. Choose **Direct BLE** to scan for the Wren Config service, including on a connected keyboard visible to BlueZ. A single match opens immediately; with multiple matches, select one or cancel.

- HID requires access to Wren’s vendor collection (`1209:5752`, usage `ff60:61`). Only 64-byte configuration packets are passed to the editor, never keyboard or media reports. On Linux, if hidraw access is restricted, use Direct BLE rather than running the app as root.
- Allow Bluetooth access when prompted. On macOS use the bundled app so the Bluetooth usage description is available; paired HID may also require Input Monitoring. Windows requires WebView2.
- Disconnect releases the HID handle or unsubscribes from configuration notifications; it does not unpair or disconnect the system keyboard. Loss of the link is detected on the next RPC, including the normal status poll.
- CI builds unsigned Linux, macOS and Windows artifacts. After extracting the Linux artifact, run `chmod +x wren-configurator` if necessary.

The standalone Cargo workspace in `src-tauri/` depends on `wren-protocol` without adding desktop dependencies to firmware. Run `cargo test --locked` and `cargo clippy --locked --all-targets -- -D warnings` there. With exactly one Wren already connected, `cargo test connected_ble_read_only -- --ignored` checks discovery, device info, live status and subscription cleanup without changing settings.

## Browser

Install Node 22+ and Rust stable. The dev, test and build scripts compile the actual dongle screens to WebAssembly and read the design names from that build. Neither generated file is checked in. To try a design without a keyboard choose **Demo mode → Screen**. See [adding a screen](../docs/dongle/screens.md).

```sh
rustup target add wasm32-unknown-unknown
npm ci
npm test        # vitest: postcard vectors, framing, mock end-to-end RPCs, WebHID / Web Bluetooth transports
npm run build   # tsc --noEmit + vite build -> dist/
npm run dev     # http://localhost:5173
```

WebHID and Web Bluetooth require Chrome or Edge on a secure origin (https or localhost).

### Browser connections

| Option | Transport | Use it for |
| --- | --- | --- |
| USB / Bluetooth | `WebHidTransport` (WebHID Raw HID `0xFF60 / 0x61`) | Wired USB, or a keyboard already paired with the computer over Bluetooth, on macOS, Windows and Linux |
| Direct BLE (GATT) | `WebBleTransport` (Wren Config GATT service) | Android, or a keyboard that is not paired with this computer |
| Demo | `MockWrenTransport` | No hardware |

- The same vendor collection is exposed on both HID links. USB reports carry no report ID (WebHID report ID 0); over Bluetooth it sits in the keyboard's HOGP report map as report ID 3. `WebHidTransport` reads the report IDs and report size from the device's descriptor, and ignores input reports from the Keyboard and Consumer collections.
- A keyboard paired before its firmware gained the Bluetooth vendor report must be forgotten and paired again, so the host re-reads the HID report map.
- On macOS a paired Bluetooth keyboard is one system HID device shared with its Keyboard collection. If opening it fails, enable the browser under System Settings → Privacy & Security → Input Monitoring and restart the browser, and pause Karabiner-Elements or Kanata (or stop them modifying Wren) while configuring.
- Direct BLE discovers the keyboard only by its advertised Wren Config service. Chromium on macOS cannot find a BLE keyboard that is already connected to the system, so use USB / Bluetooth there.

## Deployment

`.github/workflows/deploy-pages.yml` builds, tests, and deploys `web/` to GitHub Pages (https://edtoaster.github.io/wren/) on pushes to `main` that change the web app, dongle UI, simulator, workspace manifest, lockfile or toolchain, or on manual dispatch.
It requires Settings → Pages → Source set to GitHub Actions, and a public repository (or GitHub Pro) for Pages on a private repo.

## Layout

| Path | Purpose |
| --- | --- |
| `src/protocol/` | Byte-for-byte TypeScript port of `docs/protocol.md`: postcard encoder/decoder, constants, chunked framing, all RPC/Action/HoldTap/Combo/Power codecs, HID keycode table, Corne defaults, validation |
| `src/protocol/__tests__/` | Golden hex vectors (`vectors.ts`) and the vitest suite |
| `src/transport/` | `WrenTransport` interface, `WebHidTransport`, `WebBleTransport`, `MockWrenTransport` (full encode → chunk → reassemble → decode pipeline into `MockFirmware`), `WrenClient` |
| `src/transport/__tests__/` | Transport tests against fake `HIDDevice` / GATT hardware backed by `MockFirmware` (USB and Bluetooth HOGP report layouts) |
| `src/layout/` | Corne physical geometry (column stagger, thumb cluster) |
| `src/lib/` | `powerModel.ts`: closed-form port of `tools/wren-sim/src/power.rs` behind the Power tab estimate |
| `src/state/` | Device context: connection, config cache, status polling, on-demand diagnostics snapshot, dirty tracking |
| `src/components/` | Top bar, Keymap / Behaviors / Power tabs, live link diagnostics, key picker, wire inspector |

## Protocol notes

- postcard `i8` is a raw two's-complement byte. `i16` and wider types use zigzag varints, matching serde/postcard.
- Web Bluetooth does not expose the negotiated ATT MTU. Host writes therefore use 20-byte packets (16-byte payload), and notifications are reassembled at any size.
- At 20-byte packets the 16-chunk cap limits a message to 256 bytes. Host requests are small, but a worst-case `Layer` response for 42 keys (~339 B) only fits if the firmware sends notifications with an MTU above 23.
- `GetDiagnostics` (request 15, response 9) is optional. Firmware without it answers `Error(CodecError)` or `Error(Unsupported)`; `WrenClient.getDiagnostics()` maps both to `null` and the Power tab shows an inline note instead of an error.

## Power estimate and diagnostics

- Each idle tier and sleep can be switched off independently. On a dongle, the Power tab has separate settings for the halves and the USB dongle. Apply each card live, then Save to Flash. Older firmware without `GetDonglePower` (request 21) omits the dongle card.
- By default the dongle listens continuously. The halves can skip check-ins even at link factor ×1. Estimates assume this default and show battery use per half, excluding the dongle. The demo uses a dongle; open the configurator with `?mock=left` before connecting the demo to simulate a keyboard without one.
- The estimate uses Nordic's nRF52840 radio currents at 3 V with DC/DC (TX 0 dBm 4.8 mA, TX -4 dBm 3.1 mA, RX 1M 4.6 mA, RX 2M 5.2 mA) and per-event overhead calibrated against ZMK's nice!nano power profiler. It shows the SoC alone and the whole board (SoC plus about 18 µA of nice!nano v2 regulator draw).
- Every current is a projection: the firmware cannot measure current. Link parameters and power-tier residency come from the keyboard when a diagnostics snapshot is available and are labelled Negotiated or Measured; anything assumed is labelled Modeled.
- Diagnostics are read once when the Power tab opens and on Capture snapshot. The optional 3 s auto-refresh runs only while the Power tab is open, so reading diagnostics does not disturb an idle-current measurement.
