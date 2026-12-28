use core::fmt::Write;

use super::{CREAM, DARK_RED, GOLD, INK, MINT, PAPER, RED, SILK, Theme, robot};
use crate::{
    Alert, AlertKind, Align, Battery, Color, Cx, Half, Rect, Round, Scene, Side, Sprite, Target,
    WIDTH,
};

const WARNING: Rect = Rect::new(0, 120, WIDTH, 120);
const CROSS: Sprite = Sprite {
    rows: &["#...#", ".#.#.", "..#..", ".#.#.", "#...#"],
};

pub(super) fn batteries(cx: &Cx<'_>, s: &mut Scene) {
    for (x, half) in [207, 238].into_iter().zip(cx.model.halves) {
        let base = cx.model.layer == 0;
        let normal = if base { Color::hex(0x8590a8) } else { INK };
        let bad = if base { RED } else { Color::hex(0x810e0e) };
        let edge = match half {
            Half::Lost | Half::Linked(Some(..=Battery::LOW)) => bad,
            _ => normal,
        };
        s.round(
            Rect::new(x, 53, 21, 14),
            Round {
                line: Some((2, edge)),
                ..Round::default()
            },
        );
        s.fill(Rect::new(x + 21, 56, 4, 8), edge);
        match half {
            Half::Lost => s.sprite(
                &CROSS,
                if base {
                    &[(b'#', RED)]
                } else {
                    &[(b'#', DARK_RED)]
                },
                (x + 6, 55),
                2,
                false,
            ),
            Half::Searching => {
                for dx in [5, 10, 15] {
                    s.fill(Rect::new(x + dx, 59, 2, 2), edge);
                }
            }
            Half::Asleep => {
                for dx in [7, 12] {
                    s.fill(Rect::new(x + dx, 57, 3, 6), edge);
                }
            }
            Half::Linked(None) => s.fill(Rect::new(x + 6, 59, 9, 2), edge),
            Half::Linked(Some(p)) => {
                let fill = if p <= Battery::LOW {
                    bad
                } else if base {
                    MINT
                } else {
                    INK
                };
                let w = (13 * i16::from(p.min(100)) / 100).max(3);
                s.fill(Rect::new(x + 4, 57, w, 6), fill);
            }
        }
    }
}

pub(super) fn peek(cx: &Cx<'_>, s: &mut Scene) {
    s.fill(Rect::new(0, 85, WIDTH, 73), Color::hex(0x1d222d));
    s.fill(Rect::new(0, 85, WIDTH, 4), MINT);
    for ((x, side), half) in [(9, "L"), (145, "R")].into_iter().zip(cx.model.halves) {
        let mut level = heapless::String::<4>::new();
        let value = match half.battery() {
            Battery::Ok(p) | Battery::Low(p) => {
                let _ = write!(level, "{p}%");
                level.as_str()
            }
            _ => match half {
                Half::Lost => "LOST",
                Half::Asleep => "ZZZ",
                Half::Searching => "...",
                _ => "--",
            },
        };
        let bad = matches!(half, Half::Lost | Half::Linked(Some(..=Battery::LOW)));
        s.text_with(
            &SILK,
            (x, 136),
            Align::Left,
            if bad { RED } else { MINT },
            side,
            0,
            3,
        );
        s.text_with(
            &SILK,
            (x + 19, 136),
            Align::Left,
            if bad { RED } else { PAPER },
            value,
            -5,
            5,
        );
    }
}

// Corne indices run across both halves of each row, then the six thumbs.
pub(super) fn matrix(cx: &Cx<'_>, s: &mut Scene, theme: Theme) {
    for key in 0..42 {
        let thumb = key >= 36;
        let r = if thumb {
            let x = if key < 39 { 125 } else { 181 };
            Rect::new(x + (key % 3) * 15, 134, 12, 11)
        } else {
            let x = if key % 12 < 6 { 84 } else { 188 };
            Rect::new(x + (key % 6) * 13, 92 + (key / 12) * 13, 11, 11)
        };
        let base = cx.model.layer == 0;
        let down = cx.keys & (1 << key) != 0;
        // Keep the design's layer motifs distinct from live key presses.
        let hint =
            matches!((cx.model.layer, key), (1, 8 | 19..=21) | (2, 1..=3 | 8..=10) | (3, 0..=5));
        let color = match (down, base, thumb) {
            (true, false, _) => INK,
            (true, true, true) => GOLD,
            (true, true, false) => MINT,
            (false, true, true) => Color::hex(0x3c4458),
            _ if hint => theme.light,
            _ => theme.key,
        };
        s.fill(r, color);
    }
}

pub(super) fn warning(cx: &Cx<'_>, s: &mut Scene, alert: Alert) {
    let pressed = cx.pressed == Some(Target::Alert);
    s.touch(WARNING, Target::Alert);
    s.fill(WARNING, if pressed { Color::hex(0xffdf99) } else { CREAM });
    s.fill(Rect::new(0, WARNING.y, WIDTH, 4), DARK_RED);
    robot::warning(cx, s);
    for side in [Side::Left, Side::Right] {
        let half = cx.model.halves[side as usize];
        let x = if side == Side::Left { 90 } else { 184 };
        if half == Half::Lost || matches!(half.battery(), Battery::Low(_)) {
            s.round(
                Rect::new(x, 128, 78, 46),
                Round {
                    line: Some((3, DARK_RED)),
                    fill: Some(Color::hex(0xf2d79b)),
                    dashed: true,
                    ..Round::default()
                },
            );
            if half == Half::Lost {
                s.sprite(&CROSS, &[(b'#', DARK_RED)], (x + 21, 134), 7, false);
            } else {
                s.fill(Rect::new(x + 14, 141, 42, 20), INK);
                s.fill(Rect::new(x + 57, 146, 6, 10), INK);
                s.fill(Rect::new(x + 17, 144, 36, 14), CREAM);
                s.fill(Rect::new(x + 19, 146, 7, 10), DARK_RED);
            }
        } else {
            small_half(s, x, side, cx.keys);
        }
    }
    let side = if alert.side == Side::Left { "L" } else { "R" };
    let mut msg = heapless::String::<12>::new();
    let _ = match alert.kind {
        AlertKind::Low(p) => write!(msg, "{side} {p}% LOW"),
        AlertKind::Lost => write!(msg, "{side} LOST"),
        AlertKind::BothLost => write!(msg, "L+R LOST"),
    };
    s.round(
        Rect::new(26, 180, 228, 48),
        Round {
            fill: Some(DARK_RED),
            radius: [10, 10, 26, 26],
            ..Round::default()
        },
    );
    s.text_with(
        &SILK,
        (140, 216),
        Align::Center,
        Color::hex(0xfff7de),
        &msg,
        -4,
        5,
    );
}

fn small_half(s: &mut Scene, x: i16, side: Side, keys: u64) {
    let right = side == Side::Right;
    for row in 0..3 {
        for col in 0..6 {
            let key = row * 12 + if right { 6 } else { 0 } + col;
            let color = if keys & (1 << key) != 0 {
                DARK_RED
            } else if matches!(key, 16 | 19) {
                Color::hex(0x1e8a52)
            } else {
                INK
            };
            s.fill(Rect::new(x + 4 + col * 12, 129 + row * 11, 10, 9), color);
        }
    }
    for col in 0..3 {
        let key = if right { 39 } else { 36 } + col;
        let x = x + if right { 0 } else { 38 };
        s.fill(
            Rect::new(x + col * 14, 164, 11, 9),
            if keys & (1 << key) != 0 {
                DARK_RED
            } else {
                INK
            },
        );
    }
}
