# Wren Wire Protocol Specification (v1)

This document is the single source of truth shared between `crates/wren-protocol` (Rust, `no_std`) and `web/src/protocol` (TypeScript). All payloads are encoded using [`postcard`](https://postcard.jamesmunns.com/) (raw 1-byte `u8`/`i8`/`bool`, LEB128 varints for `u16`/`u32`/`u64`, zigzag varints for `i16+`, struct fields in declaration order, enum discriminants as varint `0, 1, 2, ...`).

Note on BLE MTU: Over BLE GATT, firmware negotiates ATT MTU >= 247 so multi-key `RpcResponse::Layer` payloads (up to 423 bytes for a worst-case 42-key Corne layer) fit within `MAX_CHUNKS = 16` and `MAX_RPC_PAYLOAD = 512`. Host-to-keyboard `RpcRequest` messages are at most 115 bytes (`SetDisplay` with every name at full length) and fit even at the 23-byte minimum ATT MTU, where 16 chunks carry 256 bytes.

## Constants & Transport Identifiers

| Constant | Value | Notes |
| --- | --- | --- |
| `PROTOCOL_VERSION` | `1` (`u16`) | Incremented on breaking schema changes |
| `MAX_KEYS` | `64` | Corne uses 42 positions (`0..42`) |
| `MAX_LAYERS` | `8` | Default Corne defines 3 layers (`0..3`) |
| `MAX_HOLD_TAP_PROFILES` | `8` | Default Corne defines 2 (`0 = hml`, `1 = hmr`) |
| `MAX_COMBOS` | `16` | Up to 4 trigger keys per combo |
| `MAX_COMBO_KEYS` | `4` | Fixed max keys per combo |
| `MAX_BT_PROFILES` | `4` | BLE host profiles `0..4` |
| `MAX_RPC_PAYLOAD` | `512` bytes | Reassembled `postcard` RPC message limit |
| `USB_VID` | `0x1209` | pid.codes development VID |
| `USB_PID` | `0x5752` | `"WR"` Wren PID |
| `USB_RAW_HID_USAGE_PAGE` | `0xFF60` | WebHID vendor RPC usage page |
| `USB_RAW_HID_USAGE` | `0x61` | WebHID vendor RPC usage |
| `USB_RAW_HID_REPORT_SIZE` | `64` bytes | Fixed report size for IN and OUT |

## BLE GATT UUIDs

Custom 128-bit UUID base: `5752454e-XXXX-4000-8000-00805f9b34fb` (`5752454E` = ASCII `"WREN"`).

| Service / Characteristic | UUID | Properties |
| --- | --- | --- |
| Wren Config Service | `5752454e-0001-4000-8000-00805f9b34fb` | Primary service (exposed to Host) |
| Config RPC RX | `5752454e-0002-4000-8000-00805f9b34fb` | Write, Write Without Response (Host -> Keyboard) |
| Config RPC TX | `5752454e-0003-4000-8000-00805f9b34fb` | Notify (Keyboard -> Host) |
| Wren Split Service | `5752454e-0100-4000-8000-00805f9b34fb` | Primary service (exposed by Peripheral) |
| Split Peripheral -> Central | `5752454e-0101-4000-8000-00805f9b34fb` | Notify (key events, battery, sleep ack) |
| Split Central -> Peripheral | `5752454e-0102-4000-8000-00805f9b34fb` | Write Without Response (sleep cmd, hints) |

### BLE HID Service (HOGP `0x1812`) and Raw HID RPC

The BLE HID service's Report Map is the USB interface 0 keyboard + consumer + overflow descriptor followed by the USB Raw HID vendor collection with a report ID added. Both maps are `wren_core::hid`. USB keeps the two separate interfaces (Raw HID without a report ID), so USB hosts never enumerate two `0xFF60 / 0x61` collections.

| Report ID | Usage Page / Usage | Direction | Size | Report Reference (`0x2908`) |
| --- | --- | --- | --- | --- |
| `1` | Generic Desktop `0x01` / Keyboard `0x06` | Input / Output (LEDs) | 8 B / 1 B | `[1, 1]` / `[1, 2]` |
| `2` | Consumer `0x0C` / Consumer Control `0x01` | Input | 2 B | `[2, 1]` |
| `3` | Vendor `0xFF60` / `0x61` (input usage `0x62`, output usage `0x63`) | Input (Notify) / Output (Write, Write Without Response) | 64 B / 64 B | `[3, 1]` / `[3, 2]` |
| `4` | Generic Desktop `0x01` / Keyboard `0x06` (Keyboard page usages `0x00..=0x67`, one bit each) | Input | 13 B | `[4, 1]` |

Report ID 4 is the overflow key bitmap (n-key rollover), in a Keyboard application collection of its own with no modifiers or LEDs: bit `u % 8` of byte `u / 8` is Keyboard page usage `u`. The first six held keys always travel in report ID 1, so with six or fewer keys held report ID 4 is never sent and a host that ignores it loses nothing; later keys go into the bitmap and stay there until released, even if a slot in report ID 1 frees up. Usages above `0x67` only travel in report ID 1. A usage is never in both reports. Changes go out in the order bitmap releases (4), keyboard (1), bitmap presses (4), consumer (2), so a key's modifiers are down for as long as the key is. Unchanged reports are never resent, and every report is cleared on output switch, disconnect and USB reset. On USB, report ID 4 is a 14-byte report on interface 0 (16-byte packets). Over BLE it is the last characteristic of the HID service, notified only to a host that enabled it; its subscription is persisted per profile with the other CCCDs.

All HID characteristics and descriptors require an encrypted link with the profile's bonded host. Report ID 3 carries the same 64-byte chunked RPC framing as USB Raw HID (one chunk per report, zero padded to 64 bytes): WebHID hosts use `sendReport(3, ...)` and receive `inputreport` events with `reportId = 3` over BLE, versus `reportId = 0` over USB. Output writes shorter than 64 bytes are accepted (trailing padding is optional); writes are never stored in the shared GATT table. Responses go back on the channel the request arrived on (Raw HID report ID 3 or the Config service), and the two channels are reassembled independently. Raw HID responses are only sent when the link's ATT MTU is at least 67 (`3 + 64`), so a whole report fits in one notification.

### Advertising

The advertising data carries Flags, the 16-bit HID service UUID `0x1812`, Appearance (Keyboard `0x03C1`) and, when it fits, the Complete Local Name (otherwise the name moves to the scan response). The scan response carries the 128-bit Wren Config Service UUID (`5752454e-0001-4000-8000-00805f9b34fb`) whenever it fits in the 31-byte scan response, so Web Bluetooth choosers filtering on it find the keyboard. The Config GATT service remains fully supported for Web Bluetooth hosts (e.g. Android, ChromeOS); WebHID over BLE (report ID 3) is the path for hosts such as macOS whose Web Bluetooth cannot open an already-bonded HID keyboard.

Bonded hosts upgrading from firmware without Report ID 3 must Forget and re-pair the keyboard once, so the host refreshes its cached GATT table and HID Report Map.

The stack has no Service Changed characteristic, so a host bonded to firmware without Report ID 4 keeps its cached attribute table and Report Map. The overflow characteristic is last in the HID service, so the handles that host knows for reports 1, 2 and 3 do not move: typing (up to six keys), media keys and WebHID RPC keep working, but the host never subscribes to report ID 4, so keys beyond the sixth are not sent to it. The Wren Config service follows the HID service and its handles moved by four, so Web Bluetooth configuration from such a host fails. Forget and re-pair the keyboard once to get both back.

## Chunked RPC Transport Framing

USB Raw HID (64-byte reports), BLE HID Raw HID report ID 3 (64-byte reports) and BLE GATT Config RX/TX notifications all use the exact same 4-byte chunk header so large messages split cleanly across packets:

```text
Byte 0: msg_id       (u8) - caller correlation ID echoed in response
Byte 1: seq          (u8) - 0-based chunk index (0..total_chunks - 1)
Byte 2: total_chunks (u8) - total chunks in this message (1..=16)
Byte 3: payload_len  (u8) - valid payload bytes in this chunk (0..=mtu-4)
Byte 4..4+payload_len: slice of postcard-encoded RpcRequest or RpcResponse
```

For USB Raw HID and BLE HID report ID 3, each report is padded with `0x00` bytes to exactly 64 bytes (`mtu = 64`, max 60 payload bytes per chunk). For BLE GATT, chunk size is `min(att_mtu - 3, 244)`.

## Core Schema Types (Exact Field & Discriminant Order)

### `KeyCode` (transparent `u16` wrapper)
Standard USB HID Usage Page `0x07` keyboard usages (`0x0000..=0x00E7`), plus Consumer Page `0x0C` usages encoded with bit 15 set (`0x8000 | usage_id`, e.g., `0x80CD` = Play/Pause, `0x80E9` = Vol Up, `0x80EA` = Vol Down, `0x80E2` = Mute).

### `Modifiers` (`u8` bitmask)
- Bit 0 (`0x01`): Left Ctrl
- Bit 1 (`0x02`): Left Shift
- Bit 2 (`0x04`): Left Alt
- Bit 3 (`0x08`): Left Gui
- Bit 4 (`0x10`): Right Ctrl
- Bit 5 (`0x20`): Right Shift
- Bit 6 (`0x40`): Right Alt
- Bit 7 (`0x80`): Right Gui

### `Action` (enum, varint discriminant)
0. `NoOp` — does nothing
1. `Transparent` — falls through to lower active layer
2. `Key { code: KeyCode, mods: Modifiers }` — standard key with optional modifier chord (e.g., `LS(N9)` = `(`)
3. `MomentaryLayer(u8)` — activates layer while held (`&mo`)
4. `ToggleLayer(u8)` — toggles layer on press (`&tog`)
5. `HoldTap { profile_id: u8, hold_code: KeyCode, hold_mods: Modifiers, tap_code: KeyCode, tap_mods: Modifiers }` — references a dynamic `HoldTapProfile` by `profile_id`
6. `LayerTap { profile_id: u8, layer: u8, tap_code: KeyCode, tap_mods: Modifiers }` — momentary layer on hold, key on tap
7. `BtSelect(u8)` — switch active BLE host profile (`0..4`) without dropping other connected BLE hosts; on a dongle it also makes Bluetooth the output
8. `BtClear` — disconnect the active BLE host profile and erase its bond
9. `OutputToggle` — toggle USB vs BLE host output preference; on a dongle, between USB and the active profile
10. `Bootloader` — reboot the board running the keymap (the dongle, or the left half without one) into the Adafruit UF2 bootloader (GPREGRET = `0x57`). Kept so keymaps already in flash decode; assign `BootloaderOn` instead
11. `SleepNow` — trigger immediate coordinated deep sleep
12. `BtDisconnect(u8)` — disconnect one BLE host profile slot (`0..4`) without erasing its bond
13. `BootloaderOn(Component)` — reboot the chosen board into its UF2 bootloader, whichever half the key is on. Does nothing if that board is not connected

`BtDisconnect` and `BootloaderOn` were appended after the original variants, so discriminants `0..=11` and every config already stored in flash keep their encoding. On the wire, `BtDisconnect(n)` is the two bytes `0x0C, n`. Likewise, `BootloaderOn(c)` is `0x0D, c`. Firmware built before a variant existed rejects its discriminant with `RpcError::CodecError`.

#### Bluetooth profile actions

The keyboard can hold up to `MAX_BT_PROFILES` (4) BLE host connections at the same time, one per profile slot. Exactly one slot is active and receives HID reports.

| Action | Slot affected | Connection | Bond |
| --- | --- | --- | --- |
| `BtSelect(n)` | Slot `n` becomes active | Other connected hosts stay connected; inactive links are relaxed to low-power connection parameters | Kept |
| `BtDisconnect(n)` | Slot `n` only | Slot `n` is disconnected; other slots are unaffected | Kept, so the host can reconnect later |
| `BtClear` | Active slot | Disconnected | Erased |

### `HoldTapFlavor` (enum)
0. `HoldPreferred`
1. `Balanced`
2. `TapPreferred`

### `HoldTapProfile` (struct)
```text
id: u8
flavor: HoldTapFlavor
tapping_term_ms: u16
quick_tap_ms: u16
require_prior_idle_ms: u16
hold_trigger_on_release: bool
hold_trigger_mask: u64   // bit i = key position i triggers early hold resolution
```

### `ComboDef` (struct)
```text
id: u8
enabled: bool
layer_mask: u8                   // bit L = combo active when layer L is highest active (0xFF = all)
timeout_ms: u16
keys: heapless::Vec<u8, 4>       // 2..=4 key positions
action: Action
```

### `PowerPolicy` (struct)
```text
short_idle_ms: u32               // default 60_000 (60 s, 0 = disabled)
deep_idle_ms: u32                // default 300_000 (5 min, 0 = disabled)
sleep_timeout_ms: u32            // default 7_200_000 (2 h, 0 = disabled)
short_idle_subrate: u16          // default 4 (30 ms effective split interval)
deep_idle_subrate: u16           // default 16 (120 ms effective split interval)
split_tx_power_dbm: i8           // default -4
host_tx_power_dbm: i8            // default 0
battery_report_interval_s: u16   // default 300
debounce_press_ms: u8            // default 1 (eager press)
debounce_release_ms: u8          // default 10 (deferred release)
```

The enabled idle times must increase in the order listed, and both subrates must be in `1..=500`. With a dongle, the idle times and subrates are those of the two halves.

### `DonglePower` (struct)
```text
short_idle_ms: u32               // default 0 (0 = disabled)
deep_idle_ms: u32                // default 0 (0 = disabled)
sleep_timeout_ms: u32            // default 0 (0 = disabled)
short_idle_subrate: u16          // default 4
deep_idle_subrate: u16           // default 16
```

The idle tiers of the dongle itself, with the same meaning and rules as in `PowerPolicy`. By default all are off, so the dongle serves every connection event and is never the reason a key waits. They are saved and reset with the rest of the config.

### `PowerState` (enum)
0. `Active`
1. `ShortIdle`
2. `DeepIdle`
3. `CoordinatedSleep`

### `OutputMode` (enum)
0. `Auto` (USB when VBUS connected, else BLE)
1. `Usb`
2. `Ble`

### `DeviceInfo` (struct)
```text
protocol_version: u16
firmware_major: u8
firmware_minor: u8
firmware_patch: u8
key_count: u8                    // 42 for Corne
layer_count: u8                  // 8 max
hold_tap_profile_count: u8       // 8 max
combo_count: u8                  // 16 max
has_rc_clock: bool
```

### `LiveStatus` (struct)
```text
power_state: PowerState
output_mode: OutputMode
usb_connected: bool
ble_connected: bool
active_bt_profile: u8
split_connected: bool
active_layer_mask: u8
central_battery_pct: u8          // 0..=100, 255 = unknown
peripheral_battery_pct: u8       // 0..=100, 255 = unknown
split_subrate_factor: u16        // currently active BLE subrate factor
config_dirty: bool               // true if RAM config has unsaved changes
```

### `Component` (enum)
0. `Dongle`
1. `Left`
2. `Right`

### `Components` (struct)
```rust
struct Components {
  local: Component, // The board answering: the dongle, or the left half without one.
  left: bool,       // The left half is `local` or its split link is up.
  right: bool,      // The right half's split link is up.
}
```

A half is left or right according to the firmware image it runs.

### `DisplaySettings` (struct)
```text
screen: u8                                  // screen design, below the `screens` count of response 13; `SetDisplay` takes only 0 without a screen
brightness_pct: u8                          // backlight, 1..=100
off_after_min: u8                           // idle minutes until the backlight turns off, 0 = never
host_names: [heapless::String<10>; 5]       // USB, then Bluetooth profiles 0..=3
layer_names: [heapless::String<6>; 8]       // layers 0..=7
```

The arrays have no length prefix. Each string is a varint byte length followed by that many bytes; the firmware accepts only printable ASCII (`0x20..=0x7E`), and an empty name means the screen shows its own default. Defaults: screen 1, 100 %, never off (0 minutes), host names `DESK` for Bluetooth profile 0 and `MAC` for profile 1 with the other three empty, layer names `Base`, `Nav`, `Num`, `Sys` and four empty ones.

The settings are part of the keyboard's config: `SetDisplay` applies them at once, `SaveConfig` stores them with the rest, and `ResetDefaults` restores the defaults. Choosing a screen on the dongle's touch screen stores only `screen`; it does not save other unsaved changes.

### `LinkDiagnostics` and nested records

All records below are shown in exact wire order. Four host records are inline (no length prefix); disconnected/unobserved fields default to zero. `BlePhy` discriminants: 0 unknown, 1 LE 1M, 2 LE 2M, 3 LE Coded. `ParamTuneState`: 0 idle, 1 negotiating, 2 interval ≤15 ms with latency, 3 interval ≤15 ms without latency, 4 slow host override after fallbacks.

A dongle keeps one `SplitLinkDiag` per satellite slot and reports slot 0 while it is connected, otherwise slot 1, so a link dropping in one slot does not clear the other's record; `subrate_retries` and `seq_gaps` count per slot. `att_mtu` is refreshed on the link events that follow an MTU exchange. A settled host link that keeps an interval of at most 15 ms but drops to latency 0 moves from state 2 to state 3.

```text
HostLinkDiag
  connected: bool   // Whether this slot has a connection.
  conn_interval_us: u32   // Negotiated connection interval in microseconds (zero if disconnected).
  peripheral_latency: u16   // Negotiated peripheral latency in connection events.
  supervision_timeout_ms: u16   // Negotiated supervision timeout in milliseconds.
  tx_phy: BlePhy   // Negotiated TX PHY.
  rx_phy: BlePhy   // Negotiated RX PHY.
  att_mtu: u16   // Negotiated ATT MTU in bytes.
  tune_state: ParamTuneState   // Parameter negotiation status.
  tune_rung: u8   // Last rung attempted: 0 none, 1 7.5–15 ms, 2 11.25–15 ms, 3 15–15 ms.
```

```text
SplitLinkDiag
  connected: bool   // Whether the split is connected.
  conn_interval_us: u32   // Negotiated base connection interval in microseconds.
  peripheral_latency: u16   // Negotiated peripheral latency in connection events.
  supervision_timeout_ms: u16   // Negotiated supervision timeout in milliseconds.
  subrate_factor: u16   // Current observed subrate factor.
  subrate_continuation: u16   // Current observed number of continuation events.
  tx_phy: BlePhy   // Negotiated TX PHY.
  rx_phy: BlePhy   // Negotiated RX PHY.
  att_mtu: u16   // Negotiated ATT MTU in bytes.
  subrate_retries: u16   // Subrate retries/reconciliations since boot.
  seq_gaps: u16   // Detected split batch sequence gaps since boot.
```

```text
LinkDiagnostics
  active_slot: u8   // Currently selected host slot (0..4).
  hosts: [HostLinkDiag;4]   // Observed host slots in slot order.
  split: SplitLinkDiag   // Observed split state.
  hid_queue_peak: u16   // Highest observed host HID queue depth.
  hid_queue_drops: u16   // Reports dropped due to queue overflow (saturating).
  hid_reports_sent: u32   // BLE HID notifications successfully submitted (wrapping).
  ble_notify_errors: u16   // Transient BLE notification errors recovered without disconnecting.
  max_notify_us: u32   // Longest observed notification submission time in microseconds.
  split_events_rx: u32   // Split key transitions received since boot (wrapping).
  split_batches_rx: u32   // Split batches received since boot (wrapping).
  active_ms: u32   // Milliseconds in the active power tier (saturating).
  short_idle_ms: u32   // Milliseconds in short idle (saturating).
  deep_idle_ms: u32   // Milliseconds in deep idle (saturating).
  matrix_wakes: u32   // Matrix wake events since boot (saturating).
```

### `ReconnectDiagnostics`

How fast this boot reached a host. Times are milliseconds since the firmware clock started, shortly after reset, and record the first occurrence only; 0 means it has not happened yet this boot. A wake from System OFF is a reset, so after a wake they measure the reconnect. `ReconnectPath` discriminants: 0 none (no host link yet), 1 undirected, 2 directed. `DirectedOutcome`: 0 not attempted (no wake or profile switch, an open profile, or a host whose address cannot be targeted), 1 connected, 2 timed out (the 1.28 s high-duty window ended), 3 refused by the controller, 4 cancelled (the profile, advertising mode or slot changed first).

```text
ReconnectDiagnostics
  woke_from_off: bool   // This boot was a key waking the keyboard from System OFF.
  burst: bool   // Host advertising used the 20 ms burst interval this boot.
  directed: DirectedOutcome   // What became of the boot's first directed advertisement.
  adv_start_ms: u32   // Host advertising first started.
  connect_ms: u32   // The first host link was accepted for a profile.
  trusted_ms: u32   // A host link was first encrypted with its profile's bond (or paired).
  path: ReconnectPath   // How the first host link came about.
  slot: u8   // Profile slot of the first host link.
```

## RPC Messages

### `RpcRequest` (enum)
0. `Ping(u32)`
1. `GetDeviceInfo`
2. `GetStatus`
3. `GetLayer { layer: u8 }`
4. `SetKey { layer: u8, key_index: u8, action: Action }`
5. `GetHoldTapProfile { id: u8 }`
6. `SetHoldTapProfile(HoldTapProfile)`
7. `GetCombo { id: u8 }`
8. `SetCombo(ComboDef)`
9. `GetPowerPolicy`
10. `SetPowerPolicy(PowerPolicy)`
11. `SaveConfig` — persist active `DynamicConfig` to internal flash
12. `ResetDefaults` — restore factory Corne defaults (RAM + flash)
13. `SetOutputMode(OutputMode)` — a dongle answers `Unsupported` to `Auto`, because it types only to the computer chosen. Held keys are let go on the computer left, as for `BtSelect` (see the architecture doc)
14. `EnterBootloader(Component)` — reboot one board into its UF2 bootloader. `NotConnected` if it cannot be reached; nothing reboots then. The board answering replies before it reboots. Firmware built before the target was added takes no payload and rejects this with `CodecError`
15. `GetDiagnostics` — optional; existing firmware can reject this with `CodecError` or `Unsupported`. Do not change the v1 status or identity layouts.
16. `GetReconnectDiagnostics` — optional in the same way: firmware without it answers `CodecError`, and a dongle built before it had Bluetooth computers answers `Unsupported`. Reading it is not activity.
17. `GetStatusWithBattery` — optional read of cached measurements. Use this instead of polling twice. On `CodecError` or `Unsupported`, use `GetStatus` for the rest of the connection.
18. `GetComponents` — read which boards are connected
19. `GetDisplay` — read the display settings; answered with `Display`
20. `SetDisplay(DisplaySettings)` — replace the display settings in RAM; they apply at once and set `config_dirty`. `InvalidParameter` if `brightness_pct` is outside `1..=100`, a name is not printable ASCII, or `screen` is not below `screens` (only 0 is accepted when `screens` is 0); a name longer than its capacity does not decode and gets `CodecError`. Firmware built before this request answers `CodecError`
21. `GetDonglePower` — read the dongle's own idle tiers; answered with `DonglePower`. `Unsupported` if the board answering is not a dongle, `CodecError` from firmware built before this request
22. `SetDonglePower(DonglePower)` — replace them in RAM; they apply at once and set `config_dirty`. `InvalidParameter` if they break the rules above, otherwise the same errors as `GetDonglePower`

### `RpcError` (enum)
0. `InvalidLayer`
1. `InvalidKeyIndex`
2. `InvalidProfileId`
3. `InvalidComboId`
4. `InvalidParameter`
5. `StorageError`
6. `CodecError`
7. `Unsupported`
8. `NotConnected`

### `RpcResponse` (enum)
0. `Pong(u32)`
1. `Ok`
2. `DeviceInfo(DeviceInfo)`
3. `Status(LiveStatus)`
4. `Layer { layer: u8, keys: heapless::Vec<Action, 64> }`
5. `HoldTapProfile(HoldTapProfile)`
6. `Combo(ComboDef)`
7. `PowerPolicy(PowerPolicy)`
8. `Error(RpcError)`
9. `Diagnostics(LinkDiagnostics)` — at most 156 bytes, or 10 chunks at ATT MTU 23 (16 data bytes per chunk).
10. `ReconnectDiagnostics(ReconnectDiagnostics)` — at most 21 bytes.
11. `StatusWithBattery { status: LiveStatus, central_battery_mv: u16, peripheral_battery_mv: u16 }`
12. `Components(Components)`
13. `Display { screens: u8, settings: DisplaySettings }` — `screens` is the number of screen designs the firmware has, 0 without a screen
14. `DonglePower(DonglePower)`

Response 11 carries the unchanged `LiveStatus` followed by two postcard unsigned varints, left then right. Zero means no sample is available (including a disconnected half). A nonzero measurement is independent of the percentage: for example, USB power suppresses the percentage (255), not the measured voltage. Existing `GetStatus` and split messages are unchanged.

## Split Link PDUs

### `SplitPeripheralEvent` (Peripheral -> Central, postcard-encoded)
0. `KeyEvent { row: u8, col: u8, pressed: bool }`
1. `BatteryLevel { percent: u8, millivolts: u16 }`
2. `SleepAck`
3. `Pong(u16)`
4. `KeyBatch { seq: u8, pressed_mask: u32, edges: Vec<SplitKeyEdge, 8> }`: wrapping sequence, then the varint mask, then length and one byte per edge in capture order. Bits 0–2 of an edge are the row, 3–5 the column, 7 the pressed flag; send bit 6 as zero. `pressed_mask` is every switch held on the sending half after the batch's edges, bit `row * 6 + col` (24 bits on a Corne half). Maximum length 16 bytes (15 with a 24-bit mask), inside the 20-byte value of a default-MTU notification; no RPC framing. Track sequence per connection; the first batch establishes a baseline.
   - In sequence: apply the edges in order, ignoring a press of a held key or a release of a released one, then bring the half's held keys to `pressed_mask`.
   - After a gap: count it, bring the held keys to the state before the batch (`pressed_mask` with the edges undone, newest first), apply the edges in order, and expect `seq + 1` next.
   - An empty batch only confirms `pressed_mask`. The peripheral sends one 25 ms after a burst of several keys (or a backlog) ends with nothing held, unless another key changes first, so a lost final key-up cannot leave a key stuck.
   - This layout replaced an 11-byte `KeyBatch` without `pressed_mask`; both halves must run firmware from the same release. Older central firmware understands individual `KeyEvent` only.

### `SplitCentralCommand` (Central -> Peripheral, postcard-encoded)
0. `EnterSleep`
1. `SetTxPower(i8)`
2. `SetDebounce { press_ms: u8, release_ms: u8 }`
3. `SetBatteryInterval(u16)`
4. `Ping(u16)`
5. `EnterBootloader` — close the link, then reboot into the UF2 bootloader. Not acknowledged
