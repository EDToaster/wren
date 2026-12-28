//! Pocket Bot: the layer owns the stage, the computer has its own cartridge.
//! On a warning we make room by moving the cartridge just below the layer.

mod art;
mod hosts;
mod keyboard;
mod robot;

use crate::{Align, Color, Cx, Mods, Rect, Round, Scene, Screen, Sprite, Target, View, WIDTH};
use art::SILK;

const BG: Color = Color::hex(0x141518);
const INK: Color = Color::hex(0x141210);
const PAPER: Color = Color::hex(0xf6f1e3);
const MINT: Color = Color::hex(0x67d59c);
const GOLD: Color = Color::hex(0xf4a838);
/// Pairing lasts a minute at most, with someone watching, so it may keep
/// blinking, slowly.
const PAIR_BLINK: u64 = 500;
const RED: Color = Color::hex(0xff6861);
const DARK_RED: Color = Color::hex(0xb31616);
const CREAM: Color = Color::hex(0xfff0c4);
const STAGE: Rect = Rect::new(0, 0, WIDTH, 162);
const SHORT_STAGE: Rect = Rect::new(0, 0, WIDTH, 60);

#[derive(Clone, Copy)]
struct Theme {
    stage: Color,
    ink: Color,
    key: Color,
    light: Color,
}

impl Theme {
    fn layer(layer: u8) -> Self {
        let (stage, key, light) = match layer {
            1 => (0xee8c1a, 0xb5620a, 0xfff2cc),
            2 => (0x3bc6e8, 0x157d99, 0xe8faff),
            3 => (0xb892ff, 0x6f47bd, 0xf3ebff),
            4 => (0x70d9a6, 0x26885a, 0xebfff3),
            5 => (0xff939a, 0xb54356, 0xffeced),
            6 => (0xffdb56, 0xb97b13, 0xfffae7),
            7 => (0x94baff, 0x4166be, 0xe9f2ff),
            _ => {
                return Self {
                    stage: Color::hex(0x1a1d24),
                    ink: PAPER,
                    key: Color::hex(0x2d3342),
                    light: MINT,
                };
            }
        };
        Self {
            stage: Color::hex(stage),
            ink: INK,
            key: Color::hex(key),
            light: Color::hex(light),
        }
    }
}

pub struct PocketBot;

impl Screen for PocketBot {
    fn name(&self) -> &'static str {
        "Pocket Bot"
    }

    fn switcher_pages(&self) -> u8 {
        2
    }

    fn draw(&self, cx: &Cx<'_>, s: &mut Scene) {
        s.background(BG);
        if cx.view == View::Switcher {
            hosts::switcher(cx, s);
            return;
        }
        let theme = Theme::layer(cx.model.layer);
        if let Some(alert) = cx.alert {
            layer(cx, s, theme, SHORT_STAGE);
            hosts::bar(cx, s, theme);
            keyboard::warning(cx, s, alert);
        } else {
            layer(cx, s, theme, STAGE);
            pill(cx, s, theme);
            keyboard::batteries(cx, s);
            if cx.peek {
                keyboard::peek(cx, s);
            } else {
                robot::draw(cx, s, theme);
                keyboard::matrix(cx, s, theme);
            }
            s.fill(Rect::new(0, STAGE.h - 4, WIDTH, 4), theme.key);
            hosts::bar(cx, s, theme);
        }
    }
}

const LOCK: Sprite = Sprite {
    rows: &[
        "..##..", ".#..#.", ".#..#.", "######", "######", "##oo##", "##oo##", "######",
    ],
};

fn layer(cx: &Cx<'_>, s: &mut Scene, theme: Theme, area: Rect) {
    let pressed = cx.pressed == Some(Target::Layer);
    s.touch(area, Target::Layer);
    s.fill(area, theme.stage);

    let name = cx.model.layer_name(cx.model.layer);
    let compact = cx.alert.is_some();
    // Even six W's fit at 5x if we tighten the gaps. Keep space for
    // the lock, the widest modifier chord and the rounded top corners.
    let right = if compact { 256 } else { 191 } - if cx.is_locked() { 14 } else { 0 };
    let max = right - if compact { 24 } else { 10 };
    // The grave accent sits three rows above Silkscreen's capitals.
    let largest = if compact && name.contains('`') { 5 } else { 8 };
    let scale = (5..=largest)
        .rev()
        .find(|&n| SILK.width(&name, -(n as i8), n) <= max)
        .unwrap_or(5);
    let mut spacing = -(scale as i8);
    while spacing > -9 && SILK.width(&name, spacing, scale) > max {
        spacing -= 1;
    }
    let x = 26.min(right - SILK.width(&name, spacing, scale));
    let y = if compact { 30 } else { 55 };
    let base = y + i16::from(scale) * 5 / 2 + i16::from(pressed) * 2;
    let ink = if !pressed {
        theme.ink
    } else if cx.model.layer == 0 {
        MINT
    } else {
        INK.mix(theme.stage, 6)
    };
    let width = s.text_fit_with(
        &[&SILK],
        max,
        (x, base),
        Align::Left,
        ink,
        &name,
        spacing,
        scale,
    );
    if cx.is_locked() {
        s.sprite(
            &LOCK,
            &[(b'#', INK), (b'o', CREAM)],
            (x + width + 1, y - 8),
            2,
            false,
        );
    }
}

fn modifier_label(mods: Mods, layer: u8) -> heapless::String<4> {
    let mut label = heapless::String::new();
    for (active, letter) in [
        (mods.ctrl, 'C'),
        (mods.shift, 'S'),
        (mods.alt, 'A'),
        (mods.gui, 'G'),
    ] {
        if active {
            let _ = label.push(letter);
        }
    }
    let single = match label.as_str() {
        "C" => "CTL",
        "S" => "SHF",
        "A" => "ALT",
        "G" => "CMD",
        "" if layer != 0 => {
            let _ = label.push('L');
            let _ = label.push(char::from(b'0' + layer % 10));
            return label;
        }
        _ => return label,
    };
    single.try_into().unwrap_or_default()
}

fn pill(cx: &Cx<'_>, s: &mut Scene, theme: Theme) {
    let label = modifier_label(cx.model.mods, cx.model.layer);
    if label.is_empty() {
        return;
    }
    let (bg, fg) = if cx.model.layer == 0 {
        (GOLD, INK)
    } else {
        (INK, theme.light)
    };
    let w = SILK.width(&label, -3, 3) + 8;
    s.round(
        Rect::new(264 - w, 20, w, 27),
        Round {
            fill: Some(bg),
            radius: [4; 4],
            ..Round::default()
        },
    );
    s.text_with(&SILK, (260, 41), Align::Right, fg, &label, -3, 3);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Half, SCREENS,
        fixtures::{Rig, typical},
    };

    #[test]
    fn battery_peek_and_warning_keep_the_destination_tappable() {
        let screen = SCREENS
            .iter()
            .position(|s| s.name() == PocketBot.name())
            .unwrap();
        for warning in [false, true] {
            let mut model = typical();
            model.host = 1;
            let mut rig = Rig::new(screen as u8, &model);
            rig.swipe(0, 90);
            if warning {
                model.halves[0] = Half::Linked(Some(9));
                rig.set(&model);
            }
            let name = model.host_name(model.host);
            let (label, _) = rig
                .ui
                .scene()
                .texts()
                .find(|(_, text)| *text == name.as_str())
                .unwrap();
            rig.tap_in(label);
            assert_eq!(rig.ui.view(), View::Switcher);
        }
    }
}
