# Wren web configurator

Vite + React + TypeScript configurator for the Wren firmware on a 42-key Corne. It talks to the keyboard over WebHID (USB) or Web Bluetooth (BLE). It also has a Demo Mode that runs a simulated keyboard through the real protocol code.

```sh
npm ci
npm test        # vitest: postcard vectors, framing, mock end-to-end RPCs
npm run build   # tsc --noEmit + vite build -> dist/
npm run dev     # http://localhost:5173
```

WebHID and Web Bluetooth require Chrome or Edge on a secure origin (https or localhost).

## Deployment

`.github/workflows/deploy-pages.yml` builds, tests, and deploys `web/` to GitHub Pages (https://edtoaster.github.io/wren/) on pushes to `main` that touch `web/`, or on manual dispatch.
It requires Settings → Pages → Source set to GitHub Actions, and a public repository (or GitHub Pro) for Pages on a private repo.

## Layout

| Path | Purpose |
| --- | --- |
| `src/protocol/` | Byte-for-byte TypeScript port of `docs/protocol.md`: postcard encoder/decoder, constants, chunked framing, all RPC/Action/HoldTap/Combo/Power codecs, HID keycode table, Corne defaults, validation |
| `src/protocol/__tests__/` | Golden hex vectors (`vectors.ts`) and the vitest suite |
| `src/transport/` | `WrenTransport` interface, `WebHidTransport`, `WebBleTransport`, `MockWrenTransport` (full encode → chunk → reassemble → decode pipeline into `MockFirmware`), `WrenClient` |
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
