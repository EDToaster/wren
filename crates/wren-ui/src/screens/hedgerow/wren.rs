//! The wren: a body mask, a darker wing and an eye. It faces right unless
//! flipped.

use super::{INK, art};
use crate::{Color, Rect, Round, Scene};

/// Size of the bird's box.
pub const W: i16 = 50;
/// From the top of the box to the feet.
pub const FEET: i16 = 41;
/// Light bird, for dark bays.
pub const LIGHT: Color = Color::hex(0xc48b55);
/// Dark bird, for light bays and cream panels.
pub const DARK: Color = Color::hex(0x7a4a24);

/// Top left of the wing mask within the box.
const WING: (i16, i16) = (13, 17);
/// Top left of the eye within the box.
const EYE: (i16, i16) = (33, 13);
const EYE_SIZE: i16 = 4;

/// Draws the bird with its box's top left corner at `(x, y)`.
pub fn draw(s: &mut Scene, (x, y): (i16, i16), body: Color, flip: bool) {
    // Places a part given its offset and width in the unflipped bird.
    let at = |dx: i16, w: i16| if flip { x + W - dx - w } else { x + dx };
    s.mask(&art::WREN, (x, y), body, flip);
    let wing = (at(WING.0, art::WREN_WING.w as i16), y + WING.1);
    s.mask(&art::WREN_WING, wing, body.mix(Color(0), 7), flip);
    s.round(
        Rect::new(at(EYE.0, EYE_SIZE), y + EYE.1, EYE_SIZE, EYE_SIZE),
        Round {
            fill: Some(INK),
            radius: [2; 4],
            ..Round::default()
        },
    );
}
