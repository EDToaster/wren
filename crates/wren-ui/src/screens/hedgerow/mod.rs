//! Hedgerow: a quiet field-guide hedge. Each layer is a bay of the hedge,
//! the active one wide and lit, and a wren hops along the branch to it.
//! Below runs the computer strip with both batteries; warnings and battery
//! levels show in an amber or moss band above it, so the computer stays in
//! view. The switcher puts the current computer on top and the rest below.
//!
//! - `home.rs`: the layer bays, branch, wren, computer strip and band.
//! - `switcher.rs`: the computer switcher.
//! - `wren.rs` and `parts.rs`: the bird, batteries and small marks both use.
//! - `art.toml`: fonts and masks, built into `art.rs` by `tools/ui_art.py`.

mod art;
mod home;
mod parts;
mod switcher;
mod wren;

use crate::{Color, Cx, Scene, Screen, View};

pub struct Hedgerow;

impl Screen for Hedgerow {
    fn name(&self) -> &'static str {
        "Hedgerow"
    }
    fn draw(&self, cx: &Cx<'_>, s: &mut Scene) {
        match cx.view {
            View::Home => home::draw(cx, s),
            View::Switcher => switcher::draw(cx, s),
        }
    }
}

/// Night hedge behind everything.
const BG: Color = Color::hex(0x161d17);
/// Panels: the computer strip and switcher cells.
const MOSS: Color = Color::hex(0x223024);
/// A moss panel under the finger.
const MOSS_ON: Color = Color::hex(0x2e4131);
const BARK: Color = Color::hex(0x7a5a3e);
/// Main text on dark.
const CREAM: Color = Color::hex(0xece3cc);
/// A cream panel under the finger.
const CREAM_ON: Color = Color::hex(0xd6ccb1);
/// Supporting text on dark; still 8:1 against the background.
const DIM: Color = Color::hex(0xa9b6a4);
/// Text on light bays and cream panels.
const INK: Color = Color::hex(0x161d17);
/// Pairing.
const LEAF: Color = Color::hex(0x8cc09a);
/// Warnings: brighter as well as warmer, so it shows to red-blind eyes too.
const AMBER: Color = Color::hex(0xe3a443);
const AMBER_ON: Color = Color::hex(0xc98f35);
const AMBER_INK: Color = Color::hex(0x1b1408);
const AMBER_SUB: Color = Color::hex(0x2a1f0c);
