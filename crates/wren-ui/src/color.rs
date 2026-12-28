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

#[cfg(test)]
mod tests {
    use super::Color;

    #[test]
    fn mixes_from_one_end_to_the_other() {
        let (a, b) = (Color::hex(0x161d17), Color::hex(0xece3cc));
        assert_eq!(a.mix(b, 0), a);
        assert_eq!(a.mix(b, 32), b);
        assert_eq!(Color(0).mix(Color(0xffff), 16), Color(0x7bef));
    }
}
