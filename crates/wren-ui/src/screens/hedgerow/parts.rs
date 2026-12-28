//! Small marks used by both views: batteries and waiting dots.

use super::{AMBER, CREAM, DIM, art};
use crate::{Battery, Color, Cx, Font, Half, HostLink, Rect, Round, Scene};

/// Size of an upright battery, not counting its nub.
pub const BATTERY: (i16, i16) = (12, 26);
/// Fill height of a full battery.
const BATTERY_FILL: i16 = 20;

/// An upright battery with its top left at `(x, y)`. A low or lost half is
/// amber; one never heard from is a dim cross.
pub fn battery(s: &mut Scene, (x, y): (i16, i16), half: Half) {
    let level = half.battery();
    let bad = half == Half::Lost || matches!(level, Battery::Low(_));
    let line = if bad { AMBER } else { DIM };
    s.fill(Rect::new(x + 3, y - 3, 6, 3), line);
    s.round(
        Rect::new(x, y, BATTERY.0, BATTERY.1),
        Round {
            line: Some((2, line)),
            radius: [3; 4],
            ..Round::default()
        },
    );
    match level {
        Battery::Ok(p) | Battery::Low(p) => {
            let h = (BATTERY_FILL * i16::from(p) / 100).max(2);
            let fill = if bad { AMBER } else { CREAM };
            s.fill(Rect::new(x + 3, y + 23 - h, 6, h), fill);
        }
        Battery::Unknown => {}
        Battery::Lost => s.mask(&art::CROSS, (x, y + 6), line, false),
    }
}

/// Width of [`dots`].
pub const DOTS_W: i16 = 18;

/// Steps of the [`dots`] while pairing. Pairing lasts a minute at most,
/// with someone watching, so they keep counting, slowly.
pub const PAIR_STEP: u64 = 500;
/// Steps of the [`dots`] just after a computer starts connecting.
const CONNECT_STEP: u64 = 300;

/// Three dots that fill up one by one while a computer in state `link` is
/// being waited for. A connection can take all day, so after a few seconds
/// they stay lit and still. `base` is the text baseline they sit on.
pub fn dots(
    cx: &Cx<'_>,
    s: &mut Scene,
    (x, base): (i16, i16),
    (color, bg): (Color, Color),
    link: HostLink,
) {
    let lit = match link {
        HostLink::Pairing => counting(cx, PAIR_STEP),
        _ if cx.fresh(cx.link_age) => counting(cx, CONNECT_STEP),
        _ => 3,
    };
    for i in 0..3 {
        let c = if i < lit { color } else { bg.mix(color, 10) };
        s.round(
            Rect::new(x + i16::from(i) * 7, base - 4, 4, 4),
            Round {
                fill: Some(c),
                radius: [2; 4],
                ..Round::default()
            },
        );
    }
}

/// Two blinks, one twice as slow, count 0, 1, 2, 3 and around again.
fn counting(cx: &Cx<'_>, step: u64) -> u8 {
    u8::from(cx.blink(step)) + 2 * u8::from(cx.blink(2 * step))
}

/// Fonts for computer names in the strip and on the switcher's top row.
pub static LARGE_NAMES: [&Font; 2] = [&art::SANS_BIG, &art::SANS];
/// Fonts for computer names in the switcher's grid.
pub static NAMES: [&Font; 1] = [&art::SANS];
static ANY_NAME: [&Font; 1] = [&art::SANS_SMALL];

/// `fonts` for a computer name made of letters, digits and simple marks;
/// otherwise a small font that has every printable character.
pub fn name_fonts<'a>(name: &str, fonts: &'a [&'static Font]) -> &'a [&'static Font] {
    if fonts.iter().all(|f| f.has(name)) {
        fonts
    } else {
        &ANY_NAME
    }
}
