# Wren System Architecture

Wren is a greenfield, battery-first wireless split keyboard firmware written in Rust on Embassy, paired with a WebHID/WebBluetooth configurator.

## Design Pillars

1. **Zero-polling idle execution:** Every firmware task suspends on hardware interrupts or long one-shot deadlines so `embassy-executor` drops the nRF52840 into `WFE` (System ON sleep) automatically, and enters System OFF with GPIO `SENSE` wake on deep sleep.
2. **Adaptive radio power management:** Tiered BLE 5.3 Connection Subrating on the split link, forced 2M PHY on split, per-link TX power control, bounded exponential scan/advertising backoff, and coordinated sleep between central and peripheral halves.
3. **First-class dynamic behaviors and power policy:** Keymaps, layers, named bilateral hold-tap profiles, combos, and power parameters are mutable at runtime over USB Raw HID and BLE GATT, persisted atomically to internal flash via `sequential-storage`.
4. **Dongleless-first, dongle-ready topology:** The central engine consumes key events from any number of local/remote matrix sources and outputs HID reports to an abstracted host transport (`Usb`, `Ble`, or auto-switched by VBUS), so a dedicated USB dongle compiles from the same central core with 0 local rows and 2 remote halves.

## Crate and Module Architecture

```text
+---------------------------------------------------------------+
|  web/ (Vite + React + TS)                                     |
|  WebHID (64B Raw HID) | WebBluetooth (GATT RPC) | Mock        |
+-------------------------------+-------------------------------+
                                | Chunked postcard RPC
+-------------------------------v-------------------------------+
|  crates/wren-protocol (no_std)                                |
|  KeyCode, Action, HoldTapProfile, ComboDef, PowerPolicy,      |
|  SplitMessage, RpcRequest/RpcResponse, FrameCodec, UUIDs      |
+---------------+-------------------------------+---------------+
                |                               |
+---------------v---------------+   +-----------v---------------+
|  crates/wren-core (no_std)    |   |  firmware/ (Embassy nRF)  |
|  - DynamicConfig (mutable)    |   |  - corne_left (central)   |
|  - KeymapEngine (bilateral    |   |  - corne_right (periph)   |
|    hold-tap, layers, combos)  |   |  - async_matrix (GPIOTE)  |
|  - Debouncer (eager/deferred) |   |  - embassy-usb (HID+RPC)  |
|  - PowerManager state machine |   |  - nrf-sdc + trouble-host |
|  - Default Corne 42-key map   |   |  - sequential-storage     |
+-------------------------------+   +---------------------------+
```

## Power Management State Machine

`wren_core::power::PowerManager` is pure `no_std` state logic driven by activity timestamps and link events, outputting concrete `PowerCommand` actions executed by the firmware radio and MCU layers:

| State | Entry condition | Split link | Host link | MCU |
| --- | --- | --- | --- | --- |
| `Active` | Any local or remote key event | 7.5 ms, subrate 1, 2M PHY | 7.5 ms (host negotiated), latency 30 | System ON (`WFE` between interrupts) |
| `ShortIdle` | No key events for `short_idle_ms` (default 60 s) | Subrate `short_idle_subrate` (default 4 = 30 ms) | Peripheral latency active if granted | System ON (`WFE`) |
| `DeepIdle` | No key events for `deep_idle_ms` (default 5 min) | Subrate `deep_idle_subrate` (default 16 = 120 ms) | Peripheral latency active if granted | System ON (`WFE`) |
| `CoordinatedSleep` | No key events for `sleep_timeout_ms` (default 7,200,000 ms = 2 h) | Central commands subrate 1, sends `SplitCommand::EnterSleep`, waits for the ack or a grace of three deep-idle windows (2.5–15 s; 3.6 s by default), disconnects | Disconnects cleanly | GPIO `SENSE` armed on rows, enters System OFF |

A time of 0 disables its tier, and the next enabled one follows instead.

### Power with a dongle

A dongle is plugged in and its halves run on batteries, so each side has its own tiers. `PowerPolicy` holds those of the halves, which `wren_core::SatellitePower` tracks on the dongle with one timer for both. `DonglePower` holds those of the dongle, which `PowerManager` follows. All of the dongle's are off by default.

- **Link:** the dongle's tier sets the subrate factor S, and the tier of the halves, with factor H, sets how many events they may skip (`SplitPace::split`). A half listens every H × 5 events, as on a keyboard without a dongle, so the peripheral latency is H × 5 / S − 1. With the dongle active and the halves in deep idle that is subrate 1 with latency 79: a half still listens only every 600 ms, but the dongle hears a key at the next 7.5 ms event rather than at the next 120 ms one. If a link does not take that, it falls back to the larger of S and H with latency 4, then 0.
- **Sleep:** when the halves have been idle for `sleep_timeout_ms`, the dongle sends each linked one `EnterSleep` and stays on, connected to a computer or not. It repeats the command every 5 s to a half that stays linked. A half that wakes starts a new idle period. `SleepNow` puts only the halves to sleep, unless the dongle's own sleep is enabled and no computer is connected over USB; then the dongle turns off with them. The dongle's sleep timer, like any central's, does not run while a computer is connected over USB, and it takes the halves along. A touch counts as activity for the dongle, not for the halves.
- **Search:** only the dongle can find a half that wakes, so it looks for paired halves for as long as it is on (`Search::dongle`): at 20% duty while it is active, and at 5% in its idle tiers once the fast window below has passed. The search for a half to fill a slot that was never paired still backs off and stops.
- **Status:** `LiveStatus.power_state` and the residency counters report the tier of the halves. `split_subrate_factor` is the factor of the link itself, so it stays 1 on a dongle that does not idle.

### Bounded Scan and Advertising Backoff

- When a peripheral is missing at boot or disconnects, the central scans at 20% duty for 30 s and 5% duty for 5 min, then stops. (A dongle keeps looking for halves it is paired with; see above.) Local typing cannot extend those windows. After 5 min stopped, a key can trigger a 30 s probe at 5% duty. Attaching USB while disconnected starts a fresh fast window. On a dongle with a screen, whose keys are on the halves it looks for, any touch does too, including the one that wakes a dark screen (`wren_ui::Command::Wake`).
- Similarly, unconnected BLE advertising steps down from fast (100 ms) to slow (1,000 ms) and halts before deep sleep.
- A wake burst goes in front of that ladder: 5 s at 20 ms, then the full fast window. Only two events start one: a boot whose `POWER.RESETREAS` says a key woke the half from System OFF, and (on the central) `BtSelect`. Activity during a burst neither extends nor repeats it, and later activity re-arms fast advertising as before, so typing cannot hold the radio at 20 ms. A burst costs about 250 advertising events.

### Simultaneous multi-host BLE

The ordinary left half reserves one central-role link for the split and four peripheral-role links for BLE hosts (`central_count = 1`, `peripheral_count = 4`): five links in all. Only the selected host receives keyboard and consumer reports. `BtSelect(slot)` sends an empty HID report to the outgoing host to release held keys and routes subsequent reports to the incoming host. Connection parameters are not touched: every trusted host link, active or in the background, is asked for the same low-latency parameters, so a switch needs no link-layer renegotiation (which hosts can take seconds over, and which earlier collided with in-flight updates). When both hosts are already connected, routing changes without reconnecting. Held keys are let go as on a dongle (below), so none of them reaches the new host; `OutputToggle` and `SetOutputMode` do the same when they change the computer. A switch of profile while the keys go to USB, by `OutputMode::Usb` or by `Auto` with USB connected, changes nothing for them, while `Auto` moving between USB and Bluetooth as USB comes and goes does change the computer. In `Auto` with neither USB nor the active profile connected, as while USB resets or before it first enumerates, the keys have no computer. The keys held are let go as at a switch, but if the same computer comes back, each key still held that was holding a key or modifier holds it again, without being pressed again (`KeymapEngine::step_back`). A hold-tap still undecided when the computer went, and a key held by a combo, stay up until released. If another computer comes instead, or a switch of profile means the one that had them will not get them any more, the keys stay let go; keys first pressed in the gap go to whichever computer comes next.

| Host | Requested interval | Peripheral latency | Supervision timeout |
|---|---:|---:|---:|
| Every trusted host, active or background | 7.5–15 ms (ladder minimum 7.5, 11.25, then 15 ms) | 30 | 6 s |

A background link sends no HID reports, so at latency 30 the half skips up to 30 events and wakes every 232–465 ms while idle; the active link wakes on the next event whenever it has a report to send.

Connection parameter updates (with L2CAP signaling when needed) are requests: Apple, Linux, and Windows hosts can negotiate different values. Link tuning runs one link-layer procedure at a time, 1 s after the link becomes trusted. It climbs a three-rung ladder whose requests differ only in their minimum interval (7.5, 11.25, then 15 ms), sends the rungs at least 2 s apart, and checks the negotiated values on the link after each. It stops at the first rung that leaves an interval of at most 15 ms with nonzero peripheral latency, and only then requests the 2M PHY. Zero-latency acceptance is not taken as success: a host that grants the short interval only with latency 0 (as macOS may do) is offered every rung, then kept at the short interval it granted. Diagnostics report such a link as `IntervalOnlyNoLatency` rather than `Optimal`, also when a later update keeps the interval but drops the latency. If a host that granted a fast interval later slows the link down on its own, the ladder runs again, at most three times over the life of the link and never sooner than 30 s after the previous ladder ended; a host that refused from the start is left alone.

Each host slot queues up to 64 HID reports (`bus::HID_QUEUE`), so bursts of typing and brief radio retries do not overflow it. A full queue evicts only its oldest report; every report carries the whole key state, so that loses at most an intermediate state. A report the shared packet pool cannot take at the moment is held and offered again after 5 ms, doubling up to 50 ms while the pool stays full. Deactivating a slot latches a pending release so even a rapid switch away and back flushes all-keys-up to that host before subsequent reports; the latch is cleared only once that release has actually gone out. Nordic's event length is one controller-wide setting latched as each connection or connectable advertiser starts, so the central image sets it once, to 1.875 ms, before any link exists; split and host links can never race on it. Connection event extension lets a busier event run on while the radio is free. Six 251 B transmit buffers per link match six host-stack credits per link, and the shared host packet pool holds 64 packets, so bursts of short HID notifications drain without stalling on controller credits.

### Computers on a dongle

A dongle holds both split links as central and four host links as peripheral (`central_count = 2`, `peripheral_count = 4`): six links, sized in `ble::dongle_links`. It types to one computer: USB (`OutputMode::Usb`) or the active Bluetooth profile (`OutputMode::Ble`). It refuses `Auto`, so while the chosen computer is away, keystrokes go nowhere rather than to another one. `BtSelect(n)` chooses Bluetooth profile `n`, `OutputToggle` swaps between USB and the active profile, and `BtDisconnect` and `BtClear` work as on a keyboard. When the computer that gets the keys changes, the dongle lets go, on the computer it leaves, of every held key except those holding a layer, alone or as a combo (`KeymapEngine::leave_host`). One place decides that the computer changed (`wren_core::KeyTarget`): a switch to USB or to another profile, and a new computer on the same profile, both when pairing starts there and when a new computer has paired. When the window closes with no new computer, by `StopPairing` or a timeout, the keys pressed while waiting are let go too, so they do not reach the old computer when it returns. A hold-tap or combo still undecided is dropped without typing anything. The keys it let go stay up on the new computer until they are seen released, by their release or by a split batch whose `pressed_mask` shows them up, even if a half that reconnects repeats them as presses. A half that drops out has its keys released at once; if the computer changes before it is back, the keys it was holding are let go the same way (`KeymapEngine::drop_key`), and if not, a key still held is held again when it returns. A key that kept its layer through a change of computer is the exception: if its half drops out, it stays let go until released, since pressed again it could type. Like the active profile on a keyboard, the choice is not stored: a dongle starts on USB with profile 0. A dongle with a screen pairs only from the list on the screen: a profile, empty or not, takes a new computer only while its pairing window is open, and an empty one neither advertises nor lets anyone in otherwise. Closing the window ends a pairing that has not finished and discards its bond. After `BtClear` the place shows as empty, ready to be paired from the list. Dongles without a screen, and keyboards, pair an empty profile whenever it is active, since they have no other way to.

With the screen, the touch `Pair(n)` opens Bluetooth place `n - 1` to a new computer for 60 s (`wren_core::PairingWindow`) and makes it the chosen one; on a place already waiting it starts the 60 s again. `StopPairing`, choosing another computer, a timeout, or a successful pairing closes it. `StopPairing` does nothing when no place is waiting, so the one the list sends as it closes cannot reopen a window that another choice or a pairing just closed. A computer already bonded there keeps its bond and stays out until the new one has paired: only then does the new bond replace it in flash. Each opening of the window has its own id, which goes to the radio with it and is checked right before the new bond is saved (`wren_core::Admission`). A pairing from a window that has closed by then, even one opened again since, is refused: the old computer keeps its bond and may reconnect at once. A save that has started finishes, and the new computer stays. The display settings are stored apart from the config blob, under storage key `0x50`, and the dongle's power settings under `0x51`: `SaveConfig` writes all three, and a screen chosen by touch rewrites only that key, so unsaved keymap edits stay unsaved.

Host advertising runs only for a disconnected active profile: 30 s fast, then 5 min slow, then off. Losing a background link does not start advertising or change the active route. `BtDisconnect(slot)` drops only that link and retains its bond; disconnecting the active slot also suppresses advertising through subsequent key activity. Selecting a profile or clearing the active bond removes suppression. Tapping the already-active disconnected profile starts a fresh burst and fast window, even after backoff has ended.

### Reconnecting after a wake

A wake from System OFF is a reset, so the host link has to be rebuilt from scratch while someone waits at the keys. The wake burst serves the active profile only when it holds a bond: that host is likely in reach and scanning for it. An open (unbonded) profile skips the burst and advertises undirected and discoverable at the fast interval, as before. `BtSelect` gets the same burst, since it is one deliberate press and the selected host is about to be used.

With the default `fast-reconnect` feature, the first System OFF wake burst starts immediately with undirected advertising every 20 ms. Explicit profile selection still allows one high-duty directed attempt (`ADV_DIRECT_IND`, up to 1.28 s) before the undirected burst. Both paths use the same admission and bond checks.

For a bonded reconnect, the central half asks for security as soon as the link is admitted and temporarily listens at every connection event. This local override lasts 3 s on the active profile and 600 ms on background profiles, independent of handshake progress or key activity. It does not negotiate new connection parameters. Pairing skips the override. If the controller refuses to restore normal listening twice, the link closes to avoid a permanent power penalty. Build the firmware with `--no-default-features` for directed-first wake without the listening override or early security request.

Directed advertising only reaches a host that will answer it. A host that connects from resolvable private addresses (Apple, Android) ignores `ADV_DIRECT_IND` aimed at its identity address, so the central half enables controller privacy (`support_le_privacy`) and, at boot, loads every bonded host's IRK into the controller's resolving list (device privacy mode) and enables address resolution. The controller then aims the advertisement at a fresh private address of the host, which needs the resolvable own-address type; with no local IRK the keyboard still advertises from its static address. A host that keeps its public address may instead ignore an advertisement aimed at a private address, so each profile remembers whether its last trusted link came from a private address (storage key `0x48 + slot`, written only when it changes) and is only sent directed advertising when that matches its bond: a host without an IRK always, a host with an IRK only once it has been seen using private addresses. Until that is learned (the first wake after pairing or after upgrading) such a host gets the undirected burst only. trouble-host adds bonds made since boot to the resolving list itself, but only once advertising, scanning and connecting are all idle; the boot-time priming exists because after a wake that is too late.

The split peripheral bursts on its own wake only while it is paired with a central. The central's split scan (32 ms every 160 ms, then 64 ms every 1.28 s once it backs off) always catches an advertisement every 20 ms, while one every 100 ms lands in only a third to two thirds of the windows. The peripheral never sends directed advertising: the central scans for it rather than initiating to a known address, so directed advertising would save nothing. A half still looking for its pair advertises at the fast interval.

The Bluetooth stack runs one security handshake at a time for all links. When the central half wakes first, its computer link is often still encrypting as the other half connects, and the stack refuses to encrypt the split link. The central asks again every 50 ms for up to 7 s, so the split link comes up as soon as the computer is done. A split link that fails anyway is retried after 250 ms, doubling to 5 s while it keeps failing (`wren_core::split_link`).

`RpcRequest::GetReconnectDiagnostics` reports, since boot, whether it woke from System OFF, whether host advertising used the burst, what became of the first directed advertisement, the milliseconds to the first advertising, host link and trusted (encrypted) link, and whether that link came from directed or undirected advertising.

### Battery reporting

Each half samples its battery through SAADC (`VDDH/5` on the nice!nano, an external divider on the XIAO) at `battery_report_interval_s` (default 300 s), once at boot, and again on the central whenever USB is plugged in or removed. The SAADC averages 16 conversions in one hardware burst with 40 µs acquisition per conversion. Each board converts the averaged count to millivolts before applying the shared percentage curve. Averaging reduces random noise, not systematic error in the reference or divider.

The peripheral sends `SplitPeripheralEvent::BatteryLevel` when the split link comes up and after every sample. The configurator reads both halves' last measured millivolts and percentages together via `GetStatusWithBattery`; polling does not trigger a new sample. Updating just the central exposes existing peripheral readings. Each half needs the new firmware to average its own samples.

USB power can affect the measured voltage. While VBUS is present, the percentage is unknown (255), but the configurator can still show the voltage. Zero millivolts means no reading is available, including after a split disconnect.

The ordinary left half serves BLE hosts two Battery Services (`0x180F`), following Bluetooth SIG BAS v1.1 and ZMK's `central_bas_proxy.c`, so split battery monitors (`zmk-battery-bar`, `zmk-battery-applet`, `zmk-battery-center`, BlueZ D-Bus scripts) find both halves without configuration:

| Service | Battery Level (`0x2A19`) | Presentation Format (`0x2904`) | User Description (`0x2901`) |
|---|---|---|---|
| Main (left half) | read, notify, encrypted | `04 00 AD 27 01 06 01`: `uint8`, percent, SIG description `0x0106` "main" | none, like Zephyr `CONFIG_BT_BAS` |
| Auxiliary (right half) | read, notify, encrypted | `04 00 AD 27 01 08 01`: SIG description `0x0108` "auxiliary" | `"Peripheral 0"` |

Unknown levels (255, including while charging) are never written; the last valid level stays readable. When the right half disconnects or sleeps the auxiliary level drops to 0, as with ZMK. Notifications are sent only to a host that has enabled them; enabling one immediately sends the current level. Both subscriptions are persisted per profile with the other CCCDs.

Adding the auxiliary service and the presentation format descriptors moved the handles of the services that follow, and the stack has no Service Changed characteristic. A host bonded to an older image keeps its cached attribute table, so forget and re-pair it to discover the second battery and refresh the HID handles.

On a dongle, the dongle has no battery and does not run SAADC. Its status reports the left satellite (split slot 1) as the left/central level and the right satellite (slot 0) as the peripheral level; each reads unknown while its satellite is disconnected. Its Bluetooth computers see the same two levels in the main and auxiliary Battery Services, and each drops to 0 when its satellite disconnects.

### Per-Link TX Power

- Split link (30 cm separation): default `-4 dBm` (configurable via `PowerPolicy::split_tx_power_dbm`, ~3.4 mA TX on nRF52840).
- Host link (desk range): default `0 dBm` (configurable via `PowerPolicy::host_tx_power_dbm`, ~6.4 mA TX vs 16.4 mA at +8 dBm).

## Hardware Map: Corne (6-Column, 42-Key) on `nice!nano v2`

### Flash Memory Map (Adafruit nRF52 UF2 Bootloader Compatible)

| Region | Address Range | Size | Purpose |
| --- | --- | --- | --- |
| MBR + legacy S140 slot | `0x00000000..0x00026000` | 152 KB | Untouched by UF2; allows drop-in flashing without SWD |
| Application FLASH | `0x00026000..0x000EC000` | 792 KB | Wren firmware binary (`corne_left` or `corne_right`); starts at `0x00027000` on the XIAO |
| Persistent storage | `0x000EC000..0x000F4000` | 32 KB (8 pages) | `sequential-storage` map for BLE bonds + dynamic config |
| Adafruit UF2 Bootloader | `0x000F4000..0x00100000` | 48 KB | Double-tap reset USB MSC UF2 bootloader |

### GPIO Matrix (`col2row`, 4 Rows x 6 Columns per Half)

- **Rows (both halves, input pull-down, active-high):** Row 0 = `P0.22` (D4), Row 1 = `P0.24` (D5), Row 2 = `P1.00` (D6), Row 3 = `P0.11` (D7).
- **Left columns (`0..5`, push-pull output, active-high):** `P0.31` (D21), `P0.29` (D20), `P0.02` (D19), `P1.15` (D18), `P1.13` (D15), `P1.11` (D14).
- **Right columns (`0..5` -> logical `6..11`, mirrored order):** `P1.11` (D14), `P1.13` (D15), `P1.15` (D18), `P0.02` (D19), `P0.29` (D20), `P0.31` (D21).
- **Power & housekeeping pins:** `P0.13` (`EXT_POWER`) driven LOW (no OLED/nice!view/RGB on Corne); `P0.15` blue LED kept OFF by default; battery voltage sampled via internal SAADC `VDDH/5` channel at `battery_report_interval_s` (default 300 s); see [Battery reporting](#battery-reporting).
- **Clock source:** Default build uses external 32.768 kHz XTAL (`±20 ppm`). Enabling `--features rc-clock` switches both `embassy-nrf` and `nrf-mpsl` to the internal LFRC (`rc_ctiv: 16`, `rc_temp_ctiv: 2`, `±500 ppm`) for nice!nano clones with faulty external crystals.

## Hardware Map: XIAO nRF52840 (Dactyl Cygnus 3x6)

`--features xiao-ble` builds any image for a Seeed Studio XIAO nRF52840. Keymap, protocol and configurators are unchanged: it is the same 42-key layout. The halves need not match, so a XIAO left half can run with a nice!nano right half.

| | D0 | D1 | D2 | D3 | D4 | D5 | D6 | D7 | D8 | D9 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Pin | `P0.02` | `P0.03` | `P0.28` | `P0.29` | `P0.04` | `P0.05` | `P1.11` | `P1.12` | `P1.13` | `P1.14` |
| Left half | row 0 | row 1 | row 2 | thumbs | col 0 (outer) | col 1 | col 2 | col 3 | col 4 | col 5 (inner) |
| Right half | row 0 | row 1 | row 2 | thumbs | col 6 (inner) | col 7 | col 8 | col 9 | col 10 | col 11 (outer) |

- **Matrix:** `col2row` as above. The left thumb keys are on D7, D8 and D9, the right ones on D4, D5 and D6. Unlike the Corne PCB, the right half is not mirrored in firmware. The pinout matches the [`cygnus-xiao-ble`](https://github.com/maurzo/cygnus-xiao-ble) ZMK shield.
- **Flash:** the stock bootloader ships S140 v7, so the application starts at `0x00027000` (788 KB). Storage and bootloader addresses are the same.
- **Battery:** VDDH is tied to the regulated 3.3 V rail, so the cell is read on `P0.31` (AIN7) through 1 MΩ over 510 kΩ. `P0.14`, the bottom of that divider, is held low for the whole boot and in System OFF. Letting it float would put the cell voltage on `P0.31`; the cost is about 2.8 µA.
- **Charging:** `P0.13` selects the charge current and is left floating (50 mA). `ext-power-high-z` and `reg0-dcdc` have no effect on this board.
- **QSPI flash:** the unused on-board flash is put in deep power-down at boot and its chip select is held high.
- **LED:** red LED on `P0.26`, active low, off by default.
