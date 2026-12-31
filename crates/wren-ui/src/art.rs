//! Fonts, tinted masks and pixel art. Fonts and masks are generated from
//! TTF and SVG files by `tools/ui_art.py`; sprites are typed by hand.

use crate::Color;

/// One character of a [`Font`].
#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    /// First byte in [`Font::bits`].
    pub offset: u16,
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

// Eight bytes a glyph: fonts hold hundreds of them.
const _: () = assert!(size_of::<Glyph>() == 8);

impl Font {
    pub(crate) fn glyph(&self, c: u8) -> Option<&Glyph> {
        // Letters exist in one case only in some fonts; fall back to it.
        [c, c.to_ascii_uppercase(), c.to_ascii_lowercase()]
            .iter()
            .find_map(|c| self.index(*c))
            .and_then(|i| self.glyphs.get(i))
    }
    /// Where `c` is in `chars`. Most fonts are one unbroken run of ASCII,
    /// where that is just the distance from the first character.
    fn index(&self, c: u8) -> Option<usize> {
        let (&first, &last) = (self.chars.first()?, self.chars.last()?);
        let guess = usize::from(c.wrapping_sub(first));
        if self.chars.get(guess) == Some(&c) {
            return Some(guess);
        }
        if usize::from(last.wrapping_sub(first)) + 1 == self.chars.len() {
            // Unbroken, so `c` would have been at `guess`.
            return None;
        }
        self.chars.binary_search(&c).ok()
    }
    /// Whether every character of `text` can be drawn.
    pub fn has(&self, text: &str) -> bool {
        text.bytes().all(|c| self.glyph(c).is_some())
    }
    /// Pen movement over `text` if every character can be drawn, in one pass.
    pub(crate) fn width_if_has(&self, text: &str, spacing: i8, scale: u8) -> Option<i16> {
        let mut pen = 0i32;
        let step = i32::from(spacing) * 16;
        for c in text.bytes() {
            let g = self.glyph(c)?;
            pen += i32::from(g.advance) * i32::from(scale) + step;
        }
        if pen != 0 {
            pen -= step;
        }
        Some(((pen + 8) >> 4) as i16)
    }
    /// Pen movement over `text` in pixels, with `spacing` extra between
    /// characters, at `scale`.
    pub fn width(&self, text: &str, spacing: i8, scale: u8) -> i16 {
        let mut pen = 0i32;
        let step = i32::from(spacing) * 16;
        for c in text.bytes() {
            if let Some(g) = self.glyph(c) {
                pen += i32::from(g.advance) * i32::from(scale) + step;
            }
        }
        if pen != 0 {
            pen -= step;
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

#[inline(always)]
fn put_nibble(px: &mut Color, v: u8, color: Color, packed: u32) {
    match v {
        0 => {}
        15 => *px = color,
        v => *px = px.mix_packed(packed, u32::from(ALPHA[usize::from(v)])),
    }
}

/// Lays `color` over `out` through a row of 4-bit coverage, starting at
/// pixel `x` of the row and advancing left to right.
pub(crate) fn tint_forward(bits: &[u8], x: usize, color: Color, mut out: &mut [Color]) {
    let packed = color.pack();
    let Some(bytes) = bits.get(x / 2..) else {
        return;
    };
    let mut bytes = bytes.iter();
    if x & 1 == 1 {
        let Some((px, rest)) = out.split_first_mut() else {
            return;
        };
        let Some(&b) = bytes.next() else {
            return;
        };
        put_nibble(px, b & 15, color, packed);
        out = rest;
    }
    // Two pixels from one byte, high nibble first; much of a shape's
    // rectangle is empty and much of the rest solid.
    let (pairs, tail) = out.as_chunks_mut::<2>();
    for ([p0, p1], &byte) in pairs.iter_mut().zip(bytes.by_ref()) {
        match byte {
            0 => {}
            0xff => {
                *p0 = color;
                *p1 = color;
            }
            b => {
                put_nibble(p0, b >> 4, color, packed);
                put_nibble(p1, b & 15, color, packed);
            }
        }
    }
    if let (Some(px), Some(&byte)) = (tail.first_mut(), bytes.next()) {
        put_nibble(px, byte >> 4, color, packed);
    }
}

/// Lays `color` over `out` through a row of 4-bit coverage, starting at
/// pixel `x` of the row and going backwards.
pub(crate) fn tint_flipped(bits: &[u8], mut x: usize, color: Color, out: &mut [Color]) {
    let packed = color.pack();
    // Pixels `x`, `x - 1`, ... down to 0, so no more than `x + 1`.
    let n = out.len().min(x + 1);
    let mut out = &mut out[..n];
    if x & 1 == 0 {
        let Some((px, rest)) = out.split_first_mut() else {
            return;
        };
        if let Some(&b) = bits.get(x / 2) {
            put_nibble(px, b >> 4, color, packed);
        }
        out = rest;
        x = x.wrapping_sub(1);
    }
    if out.is_empty() {
        return;
    }
    // Now `x` is odd: each byte gives its low nibble, then its high one.
    let mut bytes = bits[..=x / 2].iter().rev();
    let (pairs, tail) = out.as_chunks_mut::<2>();
    for ([p0, p1], &byte) in pairs.iter_mut().zip(bytes.by_ref()) {
        match byte {
            0 => {}
            0xff => {
                *p0 = color;
                *p1 = color;
            }
            b => {
                put_nibble(p0, b & 15, color, packed);
                put_nibble(p1, b >> 4, color, packed);
            }
        }
    }
    if let (Some(px), Some(&byte)) = (tail.first_mut(), bytes.next()) {
        put_nibble(px, byte & 15, color, packed);
    }
}

/// Lays `color` over `out` through a row of 4-bit coverage, starting at
/// pixel `x` of the row and going backwards if `flip`.
pub(crate) fn tint(bits: &[u8], x: usize, flip: bool, color: Color, out: &mut [Color]) {
    if flip {
        tint_flipped(bits, x, color, out);
    } else {
        tint_forward(bits, x, color, out);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// One pixel at a time, as `tint` was first written.
    fn plain_tint(bits: &[u8], x: usize, flip: bool, color: Color, out: &mut [Color]) {
        let xs: &mut dyn Iterator<Item = usize> = if flip {
            &mut (0..=x).rev()
        } else {
            &mut (x..bits.len() * 2)
        };
        for (px, x) in out.iter_mut().zip(xs) {
            let byte = bits[x / 2];
            match if x & 1 == 0 { byte >> 4 } else { byte & 15 } {
                0 => {}
                15 => *px = color,
                v => *px = px.mix(color, u32::from(ALPHA[usize::from(v)])),
            }
        }
    }

    #[test]
    fn tint_matches_a_plain_painter() {
        let color = Color(0xf81f);
        // Every byte, so every pair of nibbles, then runs of solid and empty
        // bytes for the whole-byte shortcuts.
        let mut bits = [0u8; 256 + 9];
        bits[..256]
            .iter_mut()
            .enumerate()
            .for_each(|(i, b)| *b = i as u8);
        bits[256..].copy_from_slice(&[0xff, 0xff, 0xff, 0, 0, 0, 0xff, 0, 0xff]);
        for len in 0..12 {
            for start in 0..bits.len() * 2 {
                for flip in [false, true] {
                    let bg: [Color; 12] = core::array::from_fn(|i| Color(0x1234 + i as u16 * 811));
                    let (mut fast, mut plain) = (bg, bg);
                    tint(&bits, start, flip, color, &mut fast[..len]);
                    plain_tint(&bits, start, flip, color, &mut plain[..len]);
                    assert_eq!(fast, plain, "x {start}, {len} px, flip {flip}");
                }
            }
        }
    }

    const G: Glyph = Glyph {
        offset: 0,
        w: 0,
        h: 0,
        x: 0,
        top: 0,
        advance: 16,
    };

    /// The binary search `glyph` used before it learned to index.
    fn plain_glyph(font: &Font, c: u8) -> Option<usize> {
        [c, c.to_ascii_uppercase(), c.to_ascii_lowercase()]
            .iter()
            .find_map(|c| font.chars.binary_search(c).ok())
    }

    #[test]
    fn glyphs_are_found_as_a_search_finds_them() {
        static RUN: Font = Font {
            chars: b" !\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ",
            glyphs: &[G; 59],
            bits: &[],
            mono: false,
            cap: 1,
        };
        static GAPS: Font = Font {
            chars: b" .0123456789ABCabcxyz",
            glyphs: &[G; 21],
            bits: &[],
            mono: false,
            cap: 1,
        };
        static LOWER: Font = Font {
            chars: b"abcdefghijklmnopqrstuvwxyz",
            glyphs: &[G; 26],
            bits: &[],
            mono: false,
            cap: 1,
        };
        static NONE: Font = Font {
            chars: b"",
            glyphs: &[],
            bits: &[],
            mono: false,
            cap: 1,
        };
        for font in [&RUN, &GAPS, &LOWER, &NONE] {
            for c in 0..=255u8 {
                let found = font.glyph(c).map(core::ptr::from_ref);
                let want = plain_glyph(font, c).map(|i| core::ptr::from_ref(&font.glyphs[i]));
                assert_eq!(found, want, "{:?} in {:?}", c as char, font.chars);
            }
        }
    }
}
