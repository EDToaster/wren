//! Fonts, tinted masks and pixel art. Fonts and masks are generated from
//! TTF and SVG files by `tools/ui_art.py`; sprites are typed by hand.

use crate::Color;

/// One character of a [`Font`].
#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    /// First byte in [`Font::bits`].
    pub offset: u32,
    /// Bitmap width.
    pub w: u8,
    /// Bitmap height.
    pub h: u8,
    /// From the pen to the left edge of the bitmap.
    pub x: i8,
    /// From the baseline up to the top edge of the bitmap.
    pub top: i8,
    /// Pen movement in sixteenths of a pixel.
    pub advance: u16,
}

/// A bitmap font for printable ASCII or part of it.
#[derive(Debug)]
pub struct Font {
    /// The characters present, in ascending order.
    pub chars: &'static [u8],
    /// One per entry of `chars`.
    pub glyphs: &'static [Glyph],
    /// 4-bit coverage, or 1-bit if `mono`; each row starts on a byte.
    pub bits: &'static [u8],
    /// 1-bit pixels, for pixel fonts drawn at a whole-number scale.
    pub mono: bool,
    /// Height of a capital letter.
    pub cap: u8,
}

impl Font {
    pub(crate) fn glyph(&self, c: u8) -> Option<&Glyph> {
        // Letters exist in one case only in some fonts; fall back to it.
        [c, c.to_ascii_uppercase(), c.to_ascii_lowercase()]
            .iter()
            .find_map(|c| self.chars.binary_search(c).ok())
            .and_then(|i| self.glyphs.get(i))
    }
    /// Whether every character of `text` can be drawn.
    pub fn has(&self, text: &str) -> bool {
        text.bytes().all(|c| self.glyph(c).is_some())
    }
    /// Pen movement over `text` in pixels, with `spacing` extra between
    /// characters, at `scale`.
    pub fn width(&self, text: &str, spacing: i8, scale: u8) -> i16 {
        let mut pen = 0i32;
        for c in text.bytes() {
            if let Some(g) = self.glyph(c) {
                pen += i32::from(g.advance) * i32::from(scale) + i32::from(spacing) * 16;
            }
        }
        if pen != 0 {
            pen -= i32::from(spacing) * 16;
        }
        ((pen + 8) >> 4) as i16
    }
    /// Bytes from one row of `g` to the next.
    pub(crate) const fn stride(&self, g: &Glyph) -> usize {
        (g.w as usize).div_ceil(if self.mono { 8 } else { 2 })
    }
}

/// A shape with soft edges, drawn in one colour.
#[derive(Debug)]
pub struct Mask {
    /// Width in pixels.
    pub w: u16,
    /// Height in pixels.
    pub h: u16,
    /// 4-bit coverage; each row starts on a byte.
    pub bits: &'static [u8],
}

/// 4-bit coverage as 32nds, exact at both ends.
const ALPHA: [u8; 16] = {
    let mut t = [0; 16];
    let mut v = 0;
    while v < 16 {
        t[v] = ((v * 32 + 7) / 15) as u8;
        v += 1;
    }
    t
};

/// Lays `color` over `out` through a row of 4-bit coverage, starting at
/// pixel `x` of the row and going backwards if `flip`.
pub(crate) fn tint(bits: &[u8], x: usize, flip: bool, color: Color, out: &mut [Color]) {
    let put = |px: &mut Color, v: u8| match v {
        0 => {}
        15 => *px = color,
        v => *px = px.mix(color, u32::from(ALPHA[usize::from(v)])),
    };
    if flip {
        for (px, x) in out.iter_mut().zip((0..=x).rev()) {
            let byte = bits[x / 2];
            put(px, if x & 1 == 0 { byte >> 4 } else { byte & 15 });
        }
        return;
    }
    let mut out = out;
    let mut bytes = bits[x / 2..].iter();
    if x & 1 == 1
        && let Some((px, rest)) = core::mem::take(&mut out).split_first_mut()
    {
        put(px, bytes.next().map_or(0, |b| b & 15));
        out = rest;
    }
    for (pair, byte) in out.chunks_mut(2).zip(bytes) {
        // Much of a shape's rectangle is empty.
        if *byte != 0 {
            put(&mut pair[0], byte >> 4);
            if let Some(px) = pair.get_mut(1) {
                put(px, byte & 15);
            }
        }
    }
}

/// Pixel art written as text: one string per row, one character per pixel.
/// Characters missing from the palette are transparent.
#[derive(Debug)]
pub struct Sprite {
    /// Rows of equal length.
    pub rows: &'static [&'static str],
}

impl Sprite {
    /// Width in art pixels.
    pub const fn w(&self) -> i16 {
        self.rows[0].len() as i16
    }
    /// Height in art pixels.
    pub const fn h(&self) -> i16 {
        self.rows.len() as i16
    }
}

/// Colours for the characters of a [`Sprite`].
pub type Palette = &'static [(u8, Color)];
