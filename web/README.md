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
| `src/state/` | Device context: connection, config cache, status polling, dirty tracking |
| `src/components/` | Top bar, Keymap / Behaviors / Power tabs, key picker, wire inspector |

## Protocol notes

- postcard `i8` is a raw two's-complement byte. `i16` and wider types use zigzag varints, matching serde/postcard.
- Web Bluetooth does not expose the negotiated ATT MTU. Host writes therefore use 20-byte packets (16-byte payload), and notifications are reassembled at any size.
- At 20-byte packets the 16-chunk cap limits a message to 256 bytes. Host requests are small, but a worst-case `Layer` response for 42 keys (~339 B) only fits if the firmware sends notifications with an MTU above 23.
