# Corne hardware acceptance

The cross-build and UF2 bounds check do not exercise a real radio, USB host,
switch matrix or battery. Use this sequence on the first pair of boards. Keep
the previous known-good UF2 for each half and use the physical reset button
to enter the bootloader if a test image does not enumerate.

## Select images

Run Cargo **in this directory** so it picks up this directory's target and
linker configuration. The build host needs libclang for Nordic's bindgen and
an Arm bare-metal C toolchain for the P-256 implementation.

| Board on the desk | Binary | Features |
|---|---|---|
| Ordinary left central | `corne_left` | none |
| Ordinary right peripheral | `corne_right` | none |
| Left central on a XIAO nRF52840 | `corne_left` | `xiao-ble` |
| Right peripheral on a XIAO nRF52840 | `corne_right` | `xiao-ble` |
| Dedicated USB dongle | `corne_left` | `dongle` |
| Left peripheral for that dongle | `corne_right` | `left-satellite` |
| Right peripheral for that dongle | `corne_right` | none |

Add `rc-clock` to the features of any individual board that requires its
internal LF oscillator. Build and convert each variant before building the
next one, because Cargo reuses the ELF filenames:

```sh
cargo build --locked --release --bin corne_left
python3 ../tools/elf2uf2.py target/thumbv7em-none-eabihf/release/corne_left target/left-xtal.uf2
```

A `xiao-ble` build must be converted for its board, or the converter rejects
it:

```sh
cargo build --locked --release --features xiao-ble --bin corne_left
python3 ../tools/elf2uf2.py --board xiao-ble target/thumbv7em-none-eabihf/release/corne_left target/left-xiao.uf2
```

Only copy a UF2 to a compatible nRF52840 UF2 bootloader configured for the
application at `0x26000` (nice!nano) or `0x27000` (XIAO). `INFO_UF2.TXT` on
the bootloader drive names the SoftDevice: S140 6.x means `0x26000`, 7.x
means `0x27000`. Both boards use the same UF2 family ID, so the bootloader
does not reject the other board's image. Confirm that the converter accepts every image;
application writes must end before `0xEC000`. The app UF2 intentionally does
not erase the config or bond partition. Do not drag a raw ELF to the drive.

## Test one subsystem at a time

1. Flash the left half alone. Verify USB enumeration (VID `1209`, PID
   `5752`), then type with the left matrix before adding a radio peer.
   Check every thumb switch, a plain modifier, a held home-row mod, and a
   consumer volume key. Verify no held keys remain after cable removal,
   host suspend/resume, or a switch of the output preference.
2. Connect the configurator over WebHID. Ping, read the status and a whole
   layer, edit one ordinary key, explicitly save, then power-cycle. Verify
   the edit survived. Change the same key without saving, reboot and verify
   the unsaved edit did not replace the saved one.
3. Power the right half and provision the empty split slots in a controlled
   location. The initial BLE pairing uses LE Secure Connections Just Works,
   not a display-confirmed passkey. Verify right keys are not mirrored,
   run a cross-half combo, then remove power from the right while holding
   a right-side modifier. Confirm the host releases the modifier. Reconnect
   without re-pairing.
4. Unplug USB and pair host A in slot 0, then select slot 1 and pair host B.
   Confirm both hosts stay connected. With a modifier held on B, select slot
   0: B should receive an all-keys-up report and A should receive the next
   keystroke without reconnecting. Repeat in reverse and test a consumer key.
   Disconnect the background slot with `BtDisconnect(slot)`: only that host
   should drop, and typing on the active host must continue. Select the
   disconnected slot and verify it reconnects without pairing. Disconnect it
   again while active: ordinary typing must not restart advertising. Tap that
   same profile to reconnect using its existing bond. With a BLE trace, check
   the negotiated intervals for active and background links rather than
   assuming the host accepted the requests: where the host accepts the
   request, both should run at 15 ms or less, and switching profiles should
   cause no connection update. Switch away and back, then type a fast burst
   at once: there should be no lag and no dropped keys. Rapidly tap keys in
   a burst over BLE and stop: output should stop at once, without a trailing
   backlog. Read a complete layer over BLE
   (multiple ATT chunks), compare it with the USB result from step 2, and
   check bond persistence after rebooting both halves.
   On a host that was bonded to an earlier image, forget and re-pair the
   keyboard first: the GATT table gained a second Battery Service, and the
   host's cached handles are stale. The same applies once more when
   upgrading across the BLE power release (`opt/ble-power-v1`). Two GATT
   changes land together there: the GAP service gained the Peripheral
   Preferred Connection Parameters characteristic (`0x2A04`), which shifts
   every later handle by +2, and the HID service gained the vendor Raw HID
   input and output reports (report ID 3, 7 more attributes, a new report
   map), which shifts the `Config` service by a further +7. The image has no
   Service Changed characteristic, so hosts keep their stale cache: forget
   the keyboard on each bonded host and pair again once after flashing,
   which covers both changes; the split halves need nothing. A split battery monitor (or `bluetoothctl`
   / BlueZ D-Bus) should then show two `0x180F` services: the main one for the
   left half and an auxiliary one described as `"Peripheral 0"` for the right.
   Unplug USB from the left half and confirm its level appears without
   waiting for the 300 s sample (it reads unknown while charging). Power off
   the right half and confirm its level drops to 0, then returns once it
   reconnects.
5. Shorten idle thresholds temporarily and monitor status while testing
   subrate changes. The controller/peer can reject a PHY or subrate request;
   verify negotiated state on the real link rather than inferring it from
   policy settings. Remove USB before testing automatic System OFF. Confirm
   either half can wake from a switch on each row, and that holding a sleep
   key through shutdown does not create a reset loop.
6. Measure current on battery, without a debug probe or USB connection.
   Compare connected active, held key, connected idle, missing peer after
   search backoff, and System OFF. Record board revision, oscillator build,
   radio interval, host OS, supply voltage, and measured current. Probe LED
   and EXT_POWER levels; compare the reported battery millivolts with a
   meter. A clone whose VDDH is a regulated rail rather than the cell needs
   a board-specific measurement path; its percentage is not a fuel gauge.

For the optional dongle topology, start with fresh split bonds: it is a
different central identity than the ordinary left board. Verify both
satellites reconnect to their original slots even in reverse power-up
order. The status should report the left satellite's battery as the left
level and the right satellite's as the right level, each unknown while that
satellite is disconnected; the dongle itself reports no battery. After discovery has timed out with both peers absent, reconnect USB
to restart the dongle's scan window; press a key on each sleeping satellite.
A bond mismatch is not a signal to silently accept a replacement
peer; replacing boards with stale split bonds needs deliberate re-provisioning.
A half whose central never confirmed the pairing is the exception: it still
pairs again by itself, even after a restart. It counts as confirmed, and
closes, the first time the link carries data. A half paired by an older image
starts out unconfirmed once, until it next links.

## Mixed XIAO and nice!nano pair

The two halves only share the split radio link, so a XIAO left half works
with a nice!nano right half running the ordinary `corne_right` image. Extra
checks for the XIAO:

1. If the board ran ZMK, flash ZMK's `settings_reset` for it first: both
   firmwares keep settings at `0xEC000`.
2. A right half that was bonded to another left half does not accept the
   XIAO. Clear its split bonds first (next section), with the image built for
   the right half's own board.
3. Unplug USB from both halves and connect the configurator over Bluetooth.
   Compare each battery badge's mV reading with a meter at that cell. The
   XIAO reads the cell through a resistor divider on P0.31, not VDDH. Allow
   one reporting interval (default 300 s) for a fresh right-half reading;
   refreshing the configurator does not force a new ADC sample.
4. Measure System OFF current. The on-board QSPI flash should be in deep
   power-down and the battery divider should account for about 2.8 uA.

## Replace a bonded split peer

The separately named maintenance image below clears **all split peers on
the flashed board**, but not its host bonds or keymap. It is not a keyboard
image. Do not flash it as part of a routine update.

```sh
cargo build --locked --release --features split-recovery --bin forget_split_bonds
python3 ../tools/elf2uf2.py target/thumbv7em-none-eabihf/release/forget_split_bonds target/forget-split-bonds.uf2
```

On a XIAO, build with `--features xiao-ble,split-recovery` and pass
`--board xiao-ble` to `elf2uf2.py`. CI builds both images, as
`forget_split_bonds.uf2` and `xiao_forget_split_bonds.uf2`.

Add `rc-clock` to the build features for a board that needs it. With both
sides physically in your possession, install the maintenance UF2 on the
central and each satellite being re-provisioned. A successful clear
automatically returns to the bootloader; a solid status LED without return
indicates a write failure (reset to retry). Install the appropriate normal
images again and perform first pairing in a controlled location. On a
dongle the clear affects **both** slots, so re-provision both satellites.
