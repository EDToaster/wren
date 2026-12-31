use super::{CREAM, DARK_RED, GOLD, INK, MINT, PAIR_BLINK, PAPER, RED, Theme};
use crate::{Color, Cx, Dir, HostLink, Rect, Scene, Sprite};

// The visor is a window. The eyes, antenna light and waving hand are
// separate items so their animation never repaints the whole robot.
const HEAD: Sprite = Sprite {
    rows: &[
        ".......|.......",
        ".......|.......",
        "..###########..",
        ".##.........##.",
        ".##.........##.",
        ".##.........##.",
        ".##.........##.",
        ".##.........##.",
        ".#############.",
        "..###########..",
    ],
};
const CROSSHAIR: Sprite = Sprite {
    rows: &["..#..", "#####", "..#.."],
};
const BRACKETS: Sprite = Sprite {
    rows: &["##...##", "#.....#", "##...##"],
};
const STAR: Sprite = Sprite {
    rows: &["...#...", "##...##", "##...##"],
};
const PANIC: Sprite = Sprite {
    rows: &[
        ".###########.",
        "##ooooooooo##",
        "##o!o!o!o!o##",
        "##oo!ooo!oo##",
        "##o!o!o!o!o##",
        "##ooooooooo##",
        "#############",
        ".###########.",
        "..!!!!!!!!!..",
        "..!!!!!!!!!..",
        "..!!!!!!!!!..",
    ],
};
const BANG: Sprite = Sprite {
    rows: &["!!", "!!", "!!", "!!", "!!", "..", "!!", "!!"],
};

pub(super) fn warning(cx: &Cx<'_>, s: &mut Scene) {
    let palette = &[(b'#', INK), (b'!', DARK_RED), (b'o', CREAM)];
    s.sprite(&PANIC, palette, (20, 135), 3, false);
    s.sprite(
        &BANG,
        palette,
        // It bounces as the warning appears, then stands still.
        (
            60,
            125 + i16::from(cx.fresh(cx.alert_age) && cx.blink(320)) * 3,
        ),
        3,
        false,
    );
}

pub(super) fn draw(cx: &Cx<'_>, s: &mut Scene, theme: Theme) {
    let swipe = match cx.drag.map(|d| d.dir) {
        Some(Dir::Left) => -1,
        Some(Dir::Right) => 1,
        _ => 0,
    };
    let x = 14 + 4 * swipe;
    let (fx, fy) = cx.finger.unwrap_or((44, 120));
    let look = if swipe != 0 {
        swipe
    } else {
        ((fx - 44) / 29).clamp(-1, 1)
    };
    let base = cx.model.layer == 0;
    const STEM: Color = Color::hex(0x8c94a8);
    let head = if base {
        &[(b'#', PAPER), (b'|', STEM)]
    } else {
        &[(b'#', INK), (b'|', INK)]
    };
    s.sprite(&HEAD, head, (x, 96), 4, false);
    s.fill(Rect::new(x + 12, 136, 36, 12), theme.light);
    let antenna = match cx.model.link() {
        // Gold while waiting. It blinks as a connection starts, and
        // slowly through pairing, which ends within a minute.
        HostLink::Connecting if !cx.fresh(cx.link_age) || cx.blink(260) => GOLD,
        HostLink::Pairing if cx.blink(PAIR_BLINK) => GOLD,
        HostLink::Away | HostLink::Empty => {
            if base {
                RED
            } else {
                DARK_RED
            }
        }
        _ => {
            if base {
                MINT
            } else {
                INK
            }
        }
    };
    s.fill(Rect::new(x + 24, 92, 12, if base { 4 } else { 8 }), antenna);
    if base {
        let wpm = cx.wpm();
        let up = wpm > 0 && cx.blink((14_000 / u64::from(wpm)).clamp(95, 400));
        s.fill(Rect::new(x + 52, if up { 124 } else { 128 }, 8, 12), PAPER);
        s.fill(Rect::new(x + 12, 108, 36, 20), Color::hex(0x161920));
        let blink = cx.pulse(4100, 150);
        let y = if blink {
            120
        } else {
            116 + ((fy - 120) / 29).clamp(-1, 1) * 4
        };
        for eye in [16, 36] {
            s.fill(
                Rect::new(x + eye + 4 * look, y, 8, if blink { 4 } else { 8 }),
                MINT,
            );
        }
    } else {
        s.fill(Rect::new(x + 12, 108, 36, 20), INK);
        s.fill(Rect::new(x + 12, 112, 36, 12), theme.light);
        let eyes = match cx.model.layer {
            1 | 4 => &CROSSHAIR,
            2 | 5 => &BRACKETS,
            _ => &STAR,
        };
        s.sprite(
            eyes,
            &[(b'#', INK)],
            (x + 30 - eyes.w() * 2 + 4 * look, 112),
            4,
            false,
        );
    }
}
