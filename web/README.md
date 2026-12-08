# Wren web configurator

Vite + React + TypeScript configurator for the Wren firmware on a 42-key Corne. It talks to the keyboard over WebHID (wired USB or a paired Bluetooth keyboard) or Web Bluetooth (direct BLE GATT). It also has a Demo Mode that runs a simulated keyboard through the real protocol code.

```sh
npm ci
npm test        # vitest: postcard vectors, framing, mock end-to-end RPCs, WebHID / Web Bluetooth transports
npm run build   # tsc --noEmit + vite build -> dist/
npm run dev     # http://localhost:5173
```

WebHID and Web Bluetooth require Chrome or Edge on a secure origin (https or localhost).

## Connecting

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

`.github/workflows/deploy-pages.yml` builds, tests, and deploys `web/` to GitHub Pages (https://edtoaster.github.io/wren/) on pushes to `main` that touch `web/`, or on manual dispatch.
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

- The estimate uses Nordic's nRF52840 radio currents at 3 V with DC/DC (TX 0 dBm 4.8 mA, TX -4 dBm 3.1 mA, RX 1M 4.6 mA, RX 2M 5.2 mA) and per-event overhead calibrated against ZMK's nice!nano power profiler. It shows the SoC alone and the whole board (SoC plus about 18 µA of nice!nano v2 regulator draw).
- Every current is a projection: the firmware cannot measure current. Link parameters and power-tier residency come from the keyboard when a diagnostics snapshot is available and are labelled Negotiated or Measured; anything assumed is labelled Modeled.
- Diagnostics are read once when the Power tab opens and on Capture snapshot. The optional 3 s auto-refresh runs only while the Power tab is open, so reading diagnostics does not disturb an idle-current measurement.
