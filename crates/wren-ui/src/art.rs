//! Fonts, tinted masks and pixel art. Fonts and masks are generated from
//! TTF and SVG files by `tools/wren-ui-assets`; sprites are typed by hand.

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
    /// Coverage of 32 at a bitmap position of `g`.
    #[inline(always)]
    pub(crate) fn alpha(&self, g: &Glyph, x: usize, y: usize) -> u32 {
        let w = usize::from(g.w);
        let at = g.offset as usize;
        if self.mono {
            let byte = self.bits[at + y * w.div_ceil(8) + x / 8];
            if byte & (0x80 >> (x & 7)) != 0 { 32 } else { 0 }
        } else {
            nibble(self.bits, at + y * w.div_ceil(2), x)
        }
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

impl Mask {
    #[inline(always)]
    pub(crate) fn alpha(&self, x: usize, y: usize) -> u32 {
        nibble(self.bits, y * usize::from(self.w).div_ceil(2), x)
    }
}

#[inline(always)]
fn nibble(bits: &[u8], row: usize, x: usize) -> u32 {
    let byte = bits[row + x / 2];
    let v = u32::from(if x & 1 == 0 { byte >> 4 } else { byte & 15 });
    // 0..=15 to 0..=32, exact at both ends.
    (v * 32 + 7) / 15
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
