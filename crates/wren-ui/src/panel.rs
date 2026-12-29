//! The 1.69" Waveshare module's wire formats. No bus or executor dependencies.

use crate::{Color, HEIGHT, Rect, Scene, Ui, WIDTH, color::to_wire, scene::Picked};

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

/// Budget for Ui::next_area. A narrow rectangle can fit more rows.
pub const STRIP_PIXELS: usize = WIDTH as usize * 12;
/// Return control to the keyboard between partial rows, even on a
/// full-width repaint with overlapping masks and text.
const SPAN: usize = WIDTH as usize / 2;

/// Paint one small piece at a time into the DMA buffer. The caller
/// yields between pieces. Returns the bytes ready to send.
pub async fn paint(
    ui: &Ui,
    area: Rect,
    out: &mut [u8; STRIP_PIXELS * 2],
    mut yield_now: impl AsyncFnMut(),
) -> usize {
    let len = area.w as usize * area.h as usize * 2;
    let scene = ui.scene();
    let picked = scene.pick(area);
    yield_now().await;
    let stride = area.w as usize * 2;
    for (i, y) in (area.y..area.bottom()).enumerate() {
        let (above, row) = out[..(i + 1) * stride].split_at_mut(i * stride);
        // Flat areas and scaled pixel art are mostly repeated rows.
        if i != 0 && scene.repeats(&picked, y) {
            row.copy_from_slice(&above[(i - 1) * stride..]);
            yield_now().await;
            continue;
        }
        for (x, bytes) in (area.x..).step_by(SPAN).zip(row.chunks_mut(SPAN * 2)) {
            span(scene, &picked, x, y, bytes);
            yield_now().await;
        }
    }
    len
}

/// Not part of [`paint`], so it is compiled here, for speed, and not with
/// the caller, for size.
#[inline(never)]
fn span(scene: &Scene, picked: &Picked, x: i16, y: i16, bytes: &mut [u8]) {
    let mut buf = [Color(0); SPAN];
    let pixels = &mut buf[..bytes.len() / 2];
    scene.row(picked, x, y, pixels);
    to_wire(pixels, bytes);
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
    fn strips_and_partial_spans_match_whole_rows_in_wire_order() {
        use core::{
            future::Future,
            pin::pin,
            task::{Context, Poll, Waker},
        };
        let mut ui = Ui::new();
        ui.refresh(1);
        let mut out = [0; STRIP_PIXELS * 2];
        let mut row = [Color(0); WIDTH as usize];
        let mut top = 0;
        let mut verify = |ui: &Ui, area: Rect| {
            let mut cx = Context::from_waker(Waker::noop());
            let n = {
                let job = pin!(paint(ui, area, &mut out, async || {}));
                let Poll::Ready(n) = job.poll(&mut cx) else {
                    panic!()
                };
                n
            };
            assert_eq!(n, (area.w * area.h) as usize * 2);
            for (bytes, y) in out[..n]
                .chunks_exact(area.w as usize * 2)
                .zip(area.y..area.bottom())
            {
                ui.paint_row(Rect::FULL, y, &mut row);
                assert!(
                    bytes
                        .iter()
                        .copied()
                        .eq(row[area.x as usize..area.right() as usize]
                            .iter()
                            .flat_map(|c| c.0.to_be_bytes()))
                );
            }
        };
        while let Some(r) = ui.next_area(STRIP_PIXELS) {
            assert_eq!(r, Rect::new(0, top, WIDTH, 12));
            verify(&ui, r);
            top += r.h;
        }
        assert_eq!(top, HEIGHT);
        verify(&ui, Rect::new(31, 105, 193, 7));
    }
}
