# Reference run

Output of `cargo run --manifest-path tools/wren-sim/Cargo.toml --release` for the supplied traces. These are simulated, not measured on a keyboard. See [model assumptions](README.md) before comparing hardware, especially the constant board load and the injected split/host failure cases.

The "after" host queue models the firmware's `bus::HID_QUEUE`: 64 reports, and a full queue evicts only its oldest report (`bus::push_report`). The "before" queue keeps the baseline's 48 reports that were all cleared when full. Split key batches carry the sender's `pressed_mask`. "after" drops are 0 in every row, so the deeper queue never filled, and the held-key cadence is 1 / 3 / 6 ms; every figure is unchanged from the run with 48 slots and the 1 / 4 / 10 ms cadence, as the deeper queue never fills and no trace hold outlasts the 1 ms window.

```text
BLE HID model — each cell before→after; interval in ms, latency in ms, delivered reports/s
host ms    pattern    taps/s    p50        p95         p99         drain       drops       reports/s
45→15      Left        10    37.1→12.6    69.5→24.5    73.2→25.1    36.7→21.7    0→0       20.2→20.3
45→15      Left        20   558.1→12.6  1101.7→24.1  1189.5→25.1  1022.2→17.2   48→0       22.4→40.1
45→15      Left        40   411.2→13.6  1516.2→24.1  1696.7→25.2  1723.0→13.0  192→0       22.4→79.9
45→15      Right       10    46.2→13.2    81.7→24.5    87.6→25.2    81.7→21.7    0→0       20.0→20.3
45→15      Right       20   904.6→14.1  1794.2→24.1  1879.6→25.2  1022.2→17.2   48→0       22.4→40.1
45→15      Right       40  2529.2→14.6  3391.7→24.5  3505.6→26.6  3523.0→13.0  152→0       22.3→79.9
45→15      Alternate   10    44.1→13.2    75.6→24.5    85.2→25.2    81.7→21.7    0→0       20.0→20.3
45→15      Alternate   20   558.1→13.6  1075.7→24.1  1189.5→25.2  1022.2→17.2   48→0       22.4→40.1
45→15      Alternate   40   543.0→13.2  1603.0→23.6  1696.5→25.1  1723.0→13.0  192→0       22.4→79.9
45→15      Chord       10   160.1→12.6   316.2→25.1   340.1→25.1   340.1→25.1    0→0       20.2→21.9
45→15      Chord       20   607.0→12.5  1141.5→25.1  1212.5→26.2  1175.6→20.6   48→0       22.4→41.6
45→15      Chord       40   551.2→13.2  1641.2→24.5  1746.7→25.1  1791.7→21.7  192→0       22.4→81.1
45→15      Roll        10   162.5→14.1   310.2→25.1   334.1→28.0   334.1→19.1    0→0       20.2→21.9
45→15      Roll        20   605.0→13.5  1126.6→24.2  1208.5→27.0  1169.6→14.6   48→0       22.4→41.6
45→15      Roll        40   571.1→13.2  1635.2→24.5  1742.7→25.2  1785.7→15.7  192→0       22.4→81.1
30→7.5     Left        10    22.1→8.2     40.2→17.0    42.6→17.6    36.7→14.2    0→0       20.2→20.3
30→7.5     Left        20   396.7→8.2    758.6→17.1   789.2→17.6   797.2→17.2    0→0       33.5→40.1
30→7.5     Left        40   388.2→9.1   1114.5→17.1  1246.7→18.1  1258.0→13.0  144→0       33.5→79.9
30→7.5     Right       10  2760.6→9.1   5280.6→17.6  5556.7→18.7  5556.7→14.2    0→0        8.4→20.3
30→7.5     Right       20  5418.2→9.2   9911.6→17.7  9931.1→18.5  9827.2→17.2   44→0        8.4→40.1
30→7.5     Right       40  6116.0→10.1  9800.2→18.1  9806.6→19.1  9808.0→13.0  204→0        8.4→79.9
30→7.5     Alternate   10    42.6→10.5   756.7→17.6   876.7→20.5   876.7→14.2    0→0       16.7→20.3
30→7.5     Alternate   20    63.5→10.2  5071.1→17.2  5524.2→54.0  5627.2→17.2    0→0       16.7→40.1
30→7.5     Alternate   40   865.7→10.5  9692.7→17.1  9937.5→25.1  9688.0→13.0   94→0       16.5→79.9
30→7.5     Chord       10   102.5→9.1    912.5→17.6  1060.1→17.6  1060.1→17.6    0→0       17.1→22.0
30→7.5     Chord       20   102.5→9.1   5040.5→17.6  5540.6→18.7  5660.6→13.1    0→0       16.9→41.7
30→7.5     Chord       40   834.5→9.1   9674.2→17.6  9840.6→18.6  9876.7→14.2   92→0       16.5→81.2
30→7.5     Roll        10   100.5→10.5   978.1→18.1  1174.1→118.0 1174.1→11.6    0→0       16.7→22.0
30→7.5     Roll        20   100.5→10.5  5156.5→17.6  5656.6→116.0 5774.6→14.6    0→0       16.7→41.6
30→7.5     Roll        40   838.5→10.5  9651.7→17.1  9752.7→100.0 9750.7→15.7   94→0       16.5→81.1

24 h trace, nominal 110 mAh; model projections, not hardware measurements
profile         half / LF     board µA (before→after)      board days       SoC-only µA         SoC-only days
BlueZ example   left XTAL        118.4 → 98.1            38.7 → 46.7        100.4 → 80.1        45.6 → 57.2
BlueZ example   left RC          119.7 → 99.4            38.3 → 46.1        101.7 → 81.4        45.1 → 56.3
BlueZ example   right XTAL        77.2 → 32.7            59.4 → 140.3        59.2 → 14.7        77.4 → 312.5
BlueZ example   right RC          79.3 → 34.8            57.8 → 131.7        61.3 → 16.8        74.7 → 272.7
macOS example   left XTAL        139.4 → 76.6            32.9 → 59.8        121.4 → 58.6        37.8 → 78.2
macOS example   left RC          140.7 → 77.9            32.6 → 58.8        122.7 → 59.9        37.4 → 76.5
```
