# Wren BLE simulator

This is a deterministic model, not firmware running on a simulated nRF52840. Run both workloads from the repository root, or select `--latency` or `--power` after Cargo's `--` separator:

```sh
cargo test --manifest-path tools/wren-sim/Cargo.toml
cargo clippy --manifest-path tools/wren-sim/Cargo.toml --all-targets -- -D warnings
cargo run --manifest-path tools/wren-sim/Cargo.toml --release
```

Default and `--bench` run both. This crate uses std and is deliberately excluded from the embedded workspace. Tests compare each host-observed key's press/release history against the original physical switches, rather than considering an eventual empty report sufficient.

## What the latency benchmark counts

Each four-second trace has 10, 20 or 40 physical taps/second, with deterministic inter-group jitter. Chords contain four keys at the same time; rolls offset those four by 2 ms each. This is a fixed workload on plain keys, not NKRO or a typing-language model. Each half uses a real `Debouncer<4,6>`; interrupt wake when idle and timed rescans while settling are modeled. Right-half events go through the real wire codec and both halves go through `CorneMatrixMap`, `DynamicConfig` and `KeymapEngine`.

| Timing assumption | Baseline configuration (c60e756) | Optimized configuration |
| --- | --- | --- |
| Held-key scan | 6 ms | 1 ms for 50 ms following an edge, 3 ms to 300 ms, then 6 ms |
| Split data | One edge per eligible anchor, subrate stuck at 4 or 16 | Up to 8 per notification; first data opens 3 continuation anchors; the modeled factor-1 update converges at the second anchor |
| Host event, first scenario | Rejected request: 45 ms, 1 report/event | Granted 15 ms, 4 reports/event |
| Host event, second scenario | Rejected request: 30 ms, 1 report/event | Granted 7.5 ms, 6 reports/event |
| Host slot backlog | 48 reports; overflow discards backlog and keeps latest | 64 reports; at capacity the oldest report is evicted |

Neither the rejected parameters nor these per-event service limits are guarantees about a host OS. The split anchor is 7.5 ms; the initial idle factor matches between configurations. The baseline models saturation of the 48-entry split and 32-entry event queues together: when a producer stalls, physical taps between scans may never be captured. It is not a cycle-accurate Embassy scheduler. The optimized workload does not saturate upstream queues. Percentiles use physical edge to host delivery time, among delivered reports. Dropped counts include both uncaptured physical transitions and discarded HID reports. Drain is last physical transition to last delivered report; throughput includes drain. Slow baseline tails under overload are queued work, not normal key-to-air times. The benchmark includes neither host OS input scheduling nor RF loss.

## What the battery model integrates

The trace begins awake and connected at the start of an eight-hour workday. In seven working hours, there are 45 minutes on task per hour and 12 seconds of 5 taps/s per working minute (35 ms holds). Hour five is lunch. The right half is absent for 30 minutes from hour three; otherwise taps alternate hands. Gaps longer than one hour allow coordinated System OFF; the next input resets the manager. The simulator advances at input/continuation events and actual `PowerManager` deadlines, integrating current over the intervening intervals. It uses old 5 s / 60 s thresholds and the old fast-scan rearm rule for the baseline, and 2 s / 15 s thresholds with real scan transitions for the optimized comparison. Both sleep after one hour. These are pinned in the model rather than read from the factory policy, which idles later (60 s / 5 min, sleep after 2 h).

The power examples assume a continuously paired host after wake. “BlueZ” models 45 ms / latency 0 before, 7.5 ms / latency 30 after. “macOS” models 30 ms / latency 0 before, 15 ms / latency 30 after. These are examples rather than measured negotiation rates. The host attends every event in Active and may skip 30 in idle. Both builds honor the requested tier factor in this workload (the latency workload separately injects a stuck subrate). The optimized satellite may skip four subrated events, but attends the packet and three continuation anchors around traffic. Its central must still attend scheduled anchors. Right-side results therefore do not depend on host OS.

| Charge-model input | Basis |
| --- | --- |
| TX 0/−4 dBm: 4.8/3.1 mA; RX 1M/2M: 4.6/5.2 mA | Typical 3 V DC/DC radio-only currents, not whole-event currents ([Nordic radio specification](https://docs.nordicsemi.com/r/bundle/ps_nrf52840/page/radio.html)). |
| XTAL/RC 0.23/0.70 µA | Oscillator currents ([Nordic clock specification](https://docs.nordicsemi.com/r/bundle/ps_nrf52840/page/clock.html)). The modeled awake floor adds 2.77 µA for retained RAM, RTC and supply allowance, based on the 2.35 µA retained-RAM any-event and 3.16 µA RTC/LFRC examples; 1.0 µA OFF is an assumption, not a universal board measurement ([Nordic sleep table](https://docs.nordicsemi.com/r/bundle/ps_nrf52840/page/_tmp/nrf52840/autodita/current/parameters.i_sleep.html)). |
| RC calibration and RX widening | Assume 7.82 µC per 8 s at stable temperature, an approximation from an earlier nRF52, not a Wren measurement ([Nordic calibration discussion](https://devzone.nordicsemi.com/f/nordic-q-a/14214/how-much-current-consumption-when-we-use-internal-32k-rc)). Model one-sided receive-window cost as RX current × combined ppm × interval. Split peers use the same local clocks (20/500 ppm); host assumed 50 ppm. |
| Connection-event charge | [ZMK's nice!nano measurements](https://raw.githubusercontent.com/zmkfirmware/zmk/8a44ef10/docs/src/data/power.js) give 23 µA host, 490 µA central split and 20 µA satellite split. Multiply by reference spacings 232.5/7.5/232.5 ms to estimate 5.35/3.68/4.65 µC per event. Subtract the estimated reference radio airtime, then add the modeled TX/RX power and PHY airtime. This is a fit to aggregate currents, not three measured event traces. |
| Scan charge | 0.45 µC per scan, fitted allowance for matrix, timer, and executor wake. Cost includes 1/10 ms press/release settling; all trace holds fit inside the initial fast window. An unconnected central spends 20%/5%/0% of its time receiving as the manager directs. |
| Constant board load | The board projection adds 18 µA in all states (15 µA supply + 3 µA peripheral quiescent in the [ZMK nice!nano v2 data](https://raw.githubusercontent.com/zmkfirmware/zmk/8a44ef10/docs/src/data/power.js)). The adjacent SoC-only column omits it, so it is not a prediction for a complete keyboard. |

Average current is integrated µC divided by 86,400 seconds. Nominal days = 110,000 µAh / average µA / 24. No LED, display, cell aging, self-discharge, battery cutoff, packet retries, reconnection airtime, or temperature-dependent charge derating is included. For a different board, add its measured quiescent current to the SoC-only result. Validate the absolute numbers using a power profiler with USB/debug disconnected and read the negotiated parameters before interpreting any difference as a firmware gain.
