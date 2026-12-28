# Add a dongle screen

Start at the root of the Wren checkout with Rust stable and Node 22 installed. The template is a working screen with two big buttons and a computer list. It uses the same Rust code in the browser and on the dongle.

1. Copy it: `cp -R docs/dongle/template crates/wren-ui/src/screens/my_screen`. In the copy's `mod.rs`, change the name in quotes from `"Starter"` to something you like. The Rust type can stay `Starter`.
2. In [screens/mod.rs](../../crates/wren-ui/src/screens/mod.rs), add `mod my_screen;` beside the other modules. Append **`&my_screen::Starter,`** inside the `SCREENS` list. Don't reorder existing entries: the keyboard saves their positions.
3. Run these commands. The first test command covers the new design even if you haven't written any tests.

```sh
cargo fmt --all
cargo test -p wren-ui --features fixtures --test screens
cargo run -p wren-ui-sim -- target/screens
rustup target add wasm32-unknown-unknown
cd web
npm ci
npm run dev
```

Open the printed address, choose **Demo mode → Screen**, then pick the picture. Tap, hold or drag inside the preview. Compare the starter with the built-in screens using the preview menu. After editing Rust, restart `npm run dev` to rebuild it. The PNGs in `target/screens` show all the test cases. To render just one design, add its lower-case name with spaces replaced by hyphens after `target/screens`.

## Change the picture

- Edit `draw` in your copy. [Cx](../../crates/wren-ui/src/ui.rs) tells you what is happening: `cx.model` has the keyboard, `cx.view` selects Home or Switcher, `cx.pressed` and `cx.drag` describe the finger. Use `cx.alert` for a warning and `cx.peek` to show battery levels after a swipe down.
- Describe the whole [Scene](../../crates/wren-ui/src/scene.rs) from back to front, starting with a background. Positions are pixels from the top left. Text uses a baseline; `text_fit` handles long names. The framework compares frames and repaints only what changed.
- Show what each computer is doing, as the template does: `HostLink::Connecting`, `Away` and `Pairing` must look different from `Ready` and `Empty`. A tap on a free place starts pairing for up to a minute, and the person has to see that it is waiting.
- Pair a visible control with `s.touch(area, target)`. Use `Layer`, `Hosts`, `Host(i)`, `Home` and `Alert` as in the template. The last overlapping target wins. The framework handles taps, swipes, holds and timeouts. A touch means what the screen showed when the finger went down: if the keyboard changed that meaning before the finger lifts or the hold is due, the touch does nothing, except that a tap on a pairing place still stops pairing. For multiple computer pages, implement `switcher_pages` and draw `cx.page`.
- To change fonts or add a tinted SVG mask, edit `art.toml`, not `art.rs`. Fonts live in `crates/wren-ui/fonts`; put SVGs beside the manifest. See [ui_art.py](../../tools/ui_art.py) for examples. With Python 3.11+, Pillow and CairoSVG for SVGs, run `python3 tools/ui_art.py my_screen` from the repository root, then `cargo fmt --all`. Commit the generated `art.rs` too.

## Animate

`Cx` has three clocks. Each asks for the next frame by itself, so call it only while the thing it moves is on screen.

- `cx.tween(age: u64, ms: u64) -> Option<i32>`: progress of a transition that began `age` ms ago and runs for `ms`, from 0 to 255 with a soft landing, then `None`. Pass an age such as `cx.layer_age` or `cx.host_age`. It asks for frames every 33 ms until it ends.
- `cx.blink(ms: u64) -> bool`: `false` for `ms`, then `true` for `ms`, and so on. It wakes the screen at each change. `blink(0)` is always `false`.
- `cx.pulse(every: u64, on: u64) -> bool`: `true` for the first `on` ms of every `every` ms, such as an eye that blinks now and then. It wakes the screen twice each `every`. `pulse(0, _)` and `pulse(_, 0)` are always `false`.

Some states last for hours: a computer that is connecting, or a warning about a half. Animate them only while `cx.fresh(age)` is `true`, for the first 3 seconds, then show a still picture that says the same thing, such as lit dots or a gold light. Pass `cx.link_age` (since the computer or any computer's link changed) or `cx.alert_age` (since `cx.alert` changed). `fresh` asks for a frame when it turns `false`.

Pairing ends within a minute and someone is watching, so it may keep a slow animation, changing at most twice a second.

## Stay within the limits

The panel is 280 × 240 with 43 px corners. Use at most 128 drawing items, 16 targets and 20 ASCII bytes per text item. Keep touch areas at least 56 × 56 px. At rest, in every state, allow at most 90 wakes and fewer than 400,000 repainted pixels per minute. While a computer is pairing, allow at most 150 wakes and fewer than 1,000,000 pixels per minute. A dark panel must stay asleep until input or a new warning.

The [shared tests](../../crates/wren-ui/tests/screens.rs) check these limits in every state, text collisions and corner clipping, partial versus full painting, taps, holds, swipes, pairing, warnings and wake-up. Inspect the pictures for legibility too.

To use your design on the keyboard, build and flash the dongle firmware with your new entry. Hold the computer area for about a second to cycle designs, or use **Screen → Apply to keyboard → Save to Flash** in the matching configurator.
