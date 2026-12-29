//! The 1.69" Waveshare module's wire formats. No bus or executor dependencies.

use crate::{Color, HEIGHT, Rect, Ui, WIDTH};

/// ST7789V2 §8.12, figure 33: MV exchanges row and column, MX mirrors
/// the physical column. Logical (x,y) writes portrait (239-y,20+x).
/// The CST816 reports portrait coordinates without the hidden 20 rows,
/// so its inverse is (touch_y,239-touch_x), not (279-touch_y,touch_x).
pub const MADCTL: u8 = 0x60;

/// The controller reports a single finger. Do not turn a malformed
/// report into a lift: that could confirm an unintended action.
#[derive(Debug, PartialEq, Eq)]
pub enum Contact {
    Point(i16, i16),
    Lift,
    Cancel,
}

/// Decode registers 0x02..=0x06, skipping the chip's gesture register.
pub fn contact([count, xh, xl, yh, yl]: [u8; 5]) -> Contact {
    if count == 0 || (count == 1 && xh >> 6 == 1) {
        return Contact::Lift;
    }
    let x = i16::from_be_bytes([xh & 15, xl]);
    let y = i16::from_be_bytes([yh & 15, yl]);
    if count != 1 || xh >> 6 == 3 || x >= HEIGHT || y >= WIDTH {
        return Contact::Cancel;
    }
    Contact::Point(y, HEIGHT - 1 - x)
}

/// CASET, RASET and RAMWR for a non-empty, clipped area. The panel
/// includes the last pixel; Rect's right and bottom edges exclude it.
pub fn window(area: Rect) -> [u8; 11] {
    let [a, b] = (area.x + 20).to_be_bytes();
    let [c, d] = (area.right() + 19).to_be_bytes();
    let [e, f] = area.y.to_be_bytes();
    let [g, h] = (area.bottom() - 1).to_be_bytes();
    [0x2a, a, b, c, d, 0x2b, e, f, g, h, 0x2c]
}

/// Budget for Ui::next_area: 16 full columns, or a few more of a low rectangle.
/// As many as fit an 8 KiB section of RAM.
pub const STRIP_PIXELS: usize = HEIGHT as usize * 16;
/// Return control to the keyboard after about this many pixels of work,
/// even on a full repaint with overlapping masks and text.
const SLICE: i16 = 450;

/// Paint one small piece at a time into the DMA buffer. The caller
/// yields between pieces. Returns how many pixels are ready to send.
pub async fn paint(
    ui: &Ui,
    area: Rect,
    out: &mut [Color; STRIP_PIXELS],
    yield_now: impl AsyncFnMut(),
) -> usize {
    let len = area.w as usize * area.h as usize;
    ui.scene()
        .paint(area, &mut out[..len], SLICE, yield_now)
        .await;
    len
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portrait_touch_is_the_inverse_of_landscape_writes() {
        for (x, y, logical) in [
            (0, 0, (0, 239)),
            (239, 0, (0, 0)),
            (0, 279, (279, 239)),
            (239, 279, (279, 0)),
            (78, 263, (263, 161)),
        ] {
            let [hi, lo] = u16::to_be_bytes(y);
            assert_eq!(
                contact([1, 0x80, x, 0x10 | hi, lo]),
                Contact::Point(logical.0, logical.1)
            );
        }
    }

    #[test]
    fn distinguish_lift_and_bad_data() {
        assert_eq!(contact([0, 0, 80, 0, 50]), Contact::Lift);
        assert_eq!(contact([1, 0x40, 80, 0, 50]), Contact::Lift);
        for data in [[255; 5], [1, 0, 240, 0, 50], [1, 0, 10, 1, 24]] {
            assert_eq!(contact(data), Contact::Cancel);
        }
    }

    #[test]
    fn windows_include_the_last_pixel_and_offset_the_long_axis_only() {
        assert_eq!(window(Rect::FULL), [42, 0, 20, 1, 43, 43, 0, 0, 0, 239, 44]);
        assert_eq!(
            window(Rect::new(236, 93, 1, 1)),
            [42, 1, 0, 1, 0, 43, 0, 93, 0, 93, 44]
        );
    }

    #[test]
    fn strips_match_whole_rows() {
        use core::{
            future::Future,
            pin::pin,
            task::{Context, Poll, Waker},
        };
        let mut ui = Ui::new();
        ui.refresh(1);
        let mut out = [Color(0); STRIP_PIXELS];
        let mut row = [Color(0); WIDTH as usize];
        let mut left = 0;
        let mut verify = |ui: &Ui, area: Rect| {
            let mut cx = Context::from_waker(Waker::noop());
            let n = {
                let job = pin!(paint(ui, area, &mut out, async || {}));
                let Poll::Ready(n) = job.poll(&mut cx) else {
                    panic!()
                };
                n
            };
            assert_eq!(n, (area.w * area.h) as usize);
            for (sent, y) in out[..n]
                .chunks_exact(area.w as usize)
                .zip(area.y..area.bottom())
            {
                ui.paint_row(Rect::FULL, y, &mut row);
                let row = &row[area.x as usize..area.right() as usize];
                assert!(sent == row);
            }
        };
        while let Some(r) = ui.next_area(STRIP_PIXELS) {
            assert_eq!(r, Rect::new(left, 0, 16.min(WIDTH - left), HEIGHT));
            verify(&ui, r);
            left += r.w;
        }
        assert_eq!(left, WIDTH);
        verify(&ui, Rect::new(31, 105, 193, 7));
    }
}
