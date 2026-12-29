/// An RGB565 colour.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Color(pub u16);

impl Color {
    /// The nearest panel colour to `0xRRGGBB`.
    pub const fn hex(rgb: u32) -> Self {
        let (r, g, b) = ((rgb >> 16) & 255, (rgb >> 8) & 255, rgb & 255);
        let r = (r * 31 + 127) / 255;
        let g = (g * 63 + 127) / 255;
        let b = (b * 31 + 127) / 255;
        Self(((r << 11) | (g << 5) | b) as u16)
    }

    /// `self` with `over` laid on top at `alpha` of 32.
    #[inline(always)]
    pub const fn mix(self, over: Self, alpha: u32) -> Self {
        const M: u32 = 0x07e0_f81f;
        let a = (self.0 as u32 | (self.0 as u32) << 16) & M;
        let b = (over.0 as u32 | (over.0 as u32) << 16) & M;
        let c = (a * (32 - alpha) + b * alpha) >> 5 & M;
        Self((c | c >> 16) as u16)
    }

    /// 8-bit red, green and blue, for host tools.
    pub const fn rgb8(self) -> [u8; 3] {
        let (r, g, b) = (self.0 >> 11, self.0 >> 5 & 63, self.0 & 31);
        [
            (r * 255 / 31) as u8,
            (g as u32 * 255 / 63) as u8,
            (b * 255 / 31) as u8,
        ]
    }
}

/// Fills `out`, eight pixels at a time: the compiler writes those as whole
/// words, and flat areas are most of every picture.
#[inline(always)]
pub(crate) fn flat(out: &mut [Color], c: Color) {
    let (blocks, rest) = out.as_chunks_mut();
    for b in blocks {
        *b = [c; 8];
    }
    for px in rest {
        *px = c;
    }
}

/// Writes pixels in the order the panel reads them, high byte first.
#[inline(always)]
pub(crate) fn to_wire(pixels: &[Color], out: &mut [u8]) {
    let (pairs, last) = pixels.as_chunks();
    let (words, rest) = out.as_chunks_mut();
    for ([a, b], out) in pairs.iter().zip(words) {
        let v = u32::from(a.0) | u32::from(b.0) << 16;
        // Swaps the bytes of both halves; a single instruction.
        *out = ((v & 0x00ff_00ff) << 8 | v >> 8 & 0x00ff_00ff).to_le_bytes();
    }
    if let ([c], [hi, lo]) = (last, rest) {
        [*hi, *lo] = c.0.to_be_bytes();
    }
}

#[cfg(test)]
mod tests {
    use super::{Color, flat, to_wire};

    #[test]
    fn fills_and_swaps_every_length() {
        for n in 0..20 {
            let mut px = [Color(0); 20];
            flat(&mut px[..n], Color(0x1234));
            assert!(px[..n].iter().all(|c| c.0 == 0x1234) && px[n..].iter().all(|c| c.0 == 0));
            let px: [Color; 20] = core::array::from_fn(|i| Color(i as u16 * 0x0b07 + 0x80));
            let mut out = [0; 40];
            to_wire(&px[..n], &mut out[..n * 2]);
            let want = px[..n].iter().flat_map(|c| c.0.to_be_bytes());
            assert!(out[..n * 2].iter().copied().eq(want));
            assert!(out[n * 2..].iter().all(|b| *b == 0));
        }
    }

    #[test]
    fn mixes_from_one_end_to_the_other() {
        let (a, b) = (Color::hex(0x161d17), Color::hex(0xece3cc));
        assert_eq!(a.mix(b, 0), a);
        assert_eq!(a.mix(b, 32), b);
        assert_eq!(Color(0).mix(Color(0xffff), 16), Color(0x7bef));
    }
}
