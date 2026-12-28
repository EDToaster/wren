# Wren dongle

A USB dongle with a small touch screen, modelled on [Prospector](https://github.com/carrefinho/prospector). It is the main keyboard, as in ZMK: it holds the keymap and the computer profiles, and both halves are plain satellites that use the same small amount of battery.

**Status: design only.** Nothing here has been built or tested on hardware, and the firmware cannot drive the screen yet.

## Parts

| Part | Notes |
| --- | --- |
| Seeed XIAO nRF52840 | Runs the dongle |
| [Waveshare 1.69" Touch LCD](https://www.waveshare.com/wiki/1.69inch_Touch_LCD_Module) | 240 × 280, mounted in landscape. Get the touch version |
| [Adafruit APDS9960](https://learn.adafruit.com/adafruit-apds9960-breakout/pinouts) | Optional light sensor, for automatic brightness |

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

## Firmware work left

The existing `dongle` build covers the keymap, USB and two satellites. It still needs:

1. A XIAO dongle pin map. The current one uses D0 to D9 for a key matrix.
2. Startup, sleep and wake without a key matrix.
3. Bluetooth computer profiles. The dongle is USB only today.
4. Display and touch drivers. A full frame is 134,400 bytes, so draw in strips and redraw only what changed. At 16 MHz a full repaint takes about 67 ms.
