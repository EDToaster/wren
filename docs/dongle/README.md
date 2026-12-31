# Wren dongle

A USB dongle with a small touch screen, modelled on [Prospector](https://github.com/carrefinho/prospector). It is the main keyboard, as in ZMK: it holds the keymap and the computer profiles, and both halves are plain satellites that use the same small amount of battery.

**Status: first hardware tests under way.** On the first dongle, the display, USB and the links to both halves work, and so does sending the left half to its bootloader over its link. Touch, Bluetooth typing and sleep are tested only on a computer.

## Screens

Two designs are built in, **Hedgerow** and **Pocket Bot**. Both show the active layer, the computer being typed to, both batteries and what the halves are doing.

| Touch | What it does |
| --- | --- |
| Swipe left or right | Next or previous computer |
| Swipe up, or tap the computer | List of computers. Tap one to switch, or an empty place to pair. Tap the place again, or leave the list, to stop pairing |
| Swipe down | Battery levels for three seconds |
| Tap a layer | Lock it. Tap it again to unlock |
| Hold a layer | Back to the base layer |
| Tap a warning | Dismiss it |
| Hold a computer in the list | Pair a new computer in its place. The old one stays until the new one has paired |
| Hold the computer for a second | Change design |

Computers only find the dongle while a place is pairing. A touch that starts while the screen is dark only wakes it, even if a key is already waking it. Any touch also has the dongle look harder for halves that are away. Names, brightness and the time until the screen turns off are on the configurator's **Screen** tab. A new dongle shows Pocket Bot at full brightness, never turns the screen off, and names the computers on BT1 and BT2 DESK and MAC.

To add your own design, follow [Add a dongle screen](screens.md).

## Power

The dongle and the halves save power separately, on the configurator's **Power** tab:

- **Dongle:** always on unless you turn on its short idle, deep idle or sleep. While it is on, it hears the first key after a pause at once and keeps looking for halves that are asleep.
- **Halves:** short idle after a minute, deep idle after five minutes and sleep after two hours, each of which can be changed or turned off. Both halves share these settings. A key wakes a sleeping half, which then takes a moment to reconnect.

The sleep key puts only the halves to sleep. The dongle turns off with them only if its own sleep is on and no computer is connected over USB.

## Parts

| Part | Notes |
| --- | --- |
| Seeed XIAO nRF52840 | Runs the dongle |
| [Waveshare 1.69" Touch LCD](https://www.waveshare.com/wiki/1.69inch_Touch_LCD_Module) | 240 × 280, mounted in landscape. Get the touch version |
| [Adafruit APDS9960](https://learn.adafruit.com/adafruit-apds9960-breakout/pinouts) | Optional light sensor. The wiring leaves room for it, but the firmware does not use it yet |

## Wiring

![Wiring diagram](wiring.png)

| Signal | Prospector | Wren dongle | nRF52840 pin |
| --- | --- | --- | --- |
| LCD_DIN | D10 | **D4** | P0.04 |
| LCD_CLK | D8 | **D5** | P0.05 |
| LCD_CS | D9 | D9 | P1.14 |
| LCD_DC | D7 | D7 | P1.12 |
| LCD_RST | D3 | D3 | P0.29 |
| LCD_BL | D6 | D6 | P1.11 |
| TP_SDA, sensor SDA | touch not connected, sensor on D4 | **D10** | P1.15 |
| TP_SCL, sensor SCL | touch not connected, sensor on D5 | **D8** | P1.13 |
| TP_RST | not connected | **D1** | P0.03 |
| TP_IRQ | not connected | **D0** | P0.02 |
| Sensor INT | D2 | D2 | P0.28 |
| Power | 3V3 and GND | 3V3 and GND | |

- **Why the display and I²C pins are swapped:** D4 and D5 are the only edge pins that [Nordic's pin table](https://docs.nordicsemi.com/r/bundle/ps_nrf52840/page/pin.html) does not limit to low-frequency signals, so the fast display lines go there. I²C still exceeds that guideline on D8 and D10, but it is much slower and mostly idle.
- **Prospector firmware will not work with this wiring.** For its stock ZMK firmware, keep the Prospector column.
- With the light sensor fitted, every pin is used. Without it, D2 is free.
- The display module already has pull-ups on the touch lines.
- If the touch chip doesn't answer or TP_IRQ stays low, the dongle restarts with USB selected instead of going into deep sleep. Check the touch wiring.

## Build and flash

Get the UF2 files from the `wren-corne-uf2` artifact of a CI run on `main`, or build them as below. The left half needs its own firmware, because it no longer holds the keymap. The right half runs its normal image.

| Board | UF2 from CI |
| --- | --- |
| Dongle | `xiao_dongle_screen.uf2` |
| Left half | `xiao_left_satellite.uf2`, or `corne_left_satellite.uf2` on a nice!nano |
| Right half | `xiao_right.uf2`, or `corne_right.uf2` on a nice!nano |
| Either half, once, to clear old pairings | `xiao_forget_split_bonds.uf2`, or `forget_split_bonds.uf2` on a nice!nano |

```sh
cd firmware
# Dongle
cargo build --release --features screen --bin corne_left
python3 ../tools/elf2uf2.py --board xiao-ble target/thumbv7em-none-eabihf/release/corne_left ../dist/xiao_dongle_screen.uf2
# Left half on a XIAO
cargo build --release --features xiao-ble,left-satellite --bin corne_right
python3 ../tools/elf2uf2.py --board xiao-ble target/thumbv7em-none-eabihf/release/corne_right ../dist/xiao_left_satellite.uf2
# Left half on a nice!nano; add rc-clock to the features if the board needs it
cargo build --release --features left-satellite --bin corne_right
python3 ../tools/elf2uf2.py target/thumbv7em-none-eabihf/release/corne_right ../dist/corne_left_satellite.uf2
```

1. The dongle starts with the factory keymap, and there is no export or import yet. If you changed yours, note it down from the configurator before flashing the half that holds it.
2. Halves that were paired with each other remember it. On each half, flash the image that clears old pairings and wait for the board to return to its bootloader drive. It keeps the keymap and the computers; see [Replace a bonded split peer](../../firmware/BRINGUP.md#replace-a-bonded-split-peer).
3. Double-tap reset on each board and copy its UF2 to the drive that appears. If you can't reach the button, see [below](#without-the-reset-button).
4. Plug in the dongle and turn on both halves. Set the keymap and the names in the configurator, then **Save to Flash**.

If the left half used to be the main keyboard, remove its old Bluetooth entry from your computers. Otherwise they keep connecting to it, which can keep the dongle out.

### Without the reset button

Plug the board into the computer over USB, then use one of these. The bootloader drive appears when it works.

- **Dongle:** press the bootloader key at the top right of the system layer.
- **Half linked to the dongle:** press the bootloader key on that half's side of the system layer.
- **Half not linked:** hold its top outer key and all three thumb keys, and nothing else, for five seconds. On the left half the top outer key is Esc. This has not been tried on hardware yet.
- **Firmware that keeps crashing:** after three crashes in a row with USB plugged in, the board goes to its bootloader by itself.

If the firmware freezes completely, only the reset button helps.
