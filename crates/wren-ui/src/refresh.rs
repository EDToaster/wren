//! When to write to the panel so that its refresh never shows half a change.
//!
//! The panel has no second buffer and no sync pin on this module, but it
//! reports the line it is refreshing (ST7789V2 §9.1.36). It refreshes from
//! the left at about twice the speed we can write. A repaint from the left
//! that starts just behind it is overtaken only after a whole refresh more,
//! which leaves room for nearly two refreshes of writing.

use crate::Rect;

/// Lines in one refresh, 22 of them blank (porch settings `0x0b`).
pub const LINES: i32 = 326;
/// Time of one line with the frame rate control `0x1a`, measured.
pub const LINE_US: u64 = 65;
/// Lines before the first visible column: the back porch and 20 hidden ones.
const FIRST: i32 = 31;
/// Kept between the refresh and the write. The count reads 0 for the first
/// 11 lines or so and the last few.
const APART: i32 = 12;
/// How late a repaint that needs all the room may start.
const LATE: i32 = 8;
/// Pixels written in one line.
const PIXELS: i32 = 125;
/// Lines spent on the commands around each piece, as measured.
const PIECE: i32 = 3;

/// The first whole number in a read of the scanline register: one dummy
/// bit, then 16 bits.
pub const fn line(raw: u32) -> i32 {
    (raw >> 15 & 0xffff) as i32
}

/// One repaint, from its first piece to its last.
#[derive(Clone, Copy, Debug)]
pub struct Repaint {
    right: i32,
    /// How long before the refresh reaches the right edge the writing has
    /// to start.
    lines: i32,
    /// Whether the refresh is known to stay clear of the rest.
    clear: bool,
    seen: Option<i32>,
}

impl Repaint {
    /// A repaint of `pieces`, in the order they are written.
    pub fn new(pieces: impl Iterator<Item = Rect> + Clone) -> Self {
        let bounds = pieces.clone().reduce(Rect::union).unwrap_or_default();
        // The refresh reaches a piece before it reaches the right edge, so
        // the piece needs as much more room as it starts away from there.
        // Writing also stops where the refresh has yet to pass a piece.
        let (mut first, mut spent, mut lines) = (None, 0, 0);
        for piece in pieces {
            let passed = i32::from(piece.right() - *first.get_or_insert(piece.right()));
            // In pixels, to round only once.
            spent = spent.max(passed * PIXELS) + piece.area() + PIECE * PIXELS;
            let after = i32::from(bounds.right() - piece.x);
            lines = lines.max(spent / PIXELS + after + 1);
        }
        Self {
            right: i32::from(bounds.right()) + FIRST,
            lines,
            clear: false,
            seen: None,
        }
    }

    /// Whether all of it fits between two refreshes, started at `line`.
    fn fits(&self, line: i32) -> bool {
        self.lines <= LINES - line + self.right - APART
    }

    /// Whether to ask the panel for its line before the next piece.
    pub fn unsure(&self) -> bool {
        !self.clear
    }

    /// How many lines to wait, at `line`, before writing a piece that ends
    /// at `right`, always less than one refresh. Ask again after waiting; 0
    /// means write it now.
    pub fn wait(&mut self, line: i32, right: i16) -> i32 {
        // Not a line at all: the panel did not answer.
        if !(0..LINES).contains(&line) {
            return 0;
        }
        let behind = i32::from(right) + FIRST + APART;
        match self.seen {
            None => {
                // All of it fits in front of the refresh.
                if line + self.lines + APART <= self.right {
                    self.clear = true;
                    return 0;
                }
                if line < behind {
                    return behind - line;
                }
                // The next refresh must not catch up with the end.
                if !self.fits(line) && line > behind + LATE {
                    return LINES - line + behind;
                }
            }
            // A new refresh has begun, so the last one passed everything.
            Some(seen) if line < seen => self.clear = true,
            Some(_) if line < behind => return behind - line,
            Some(_) => {}
        }
        self.seen = Some(line);
        self.clear |= line >= self.right + APART;
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HEIGHT, WIDTH, panel::STRIP_PIXELS, scene::Shown};
    use std::vec::Vec;

    fn pieces(areas: &[Rect]) -> Vec<Rect> {
        let mut shown = Shown::new();
        for area in areas {
            shown.mark(*area);
        }
        shown.pieces(STRIP_PIXELS).collect()
    }

    /// Writes `pieces` as the panel refreshes, starting at time `now` in
    /// lines. Checks that one refresh shows all of the change and the one
    /// before none of it. Returns the lines spent waiting.
    fn check(pieces: &[Rect], now: f64, speed: f64) -> f64 {
        let reported = |t: f64| {
            let line = t.rem_euclid(f64::from(LINES)) as i32;
            if (11..318).contains(&line) { line } else { 0 }
        };
        // The number of refreshes that have read this column by `t`.
        let passes = |x: i16, t: f64| {
            ((t - f64::from(i32::from(x) + FIRST)) / f64::from(LINES)).floor() as i32
        };
        let mut job = Repaint::new(pieces.iter().copied());
        let (mut t, mut waited, mut first) = (now, 0.0, None);
        for piece in pieces {
            while job.unsure() {
                let lines = job.wait(reported(t), piece.right());
                // Reading the line takes time too.
                t += 0.8 + f64::from(lines);
                waited += f64::from(lines);
                if lines == 0 {
                    break;
                }
            }
            // 32 Mbit/s, and as measured 0.2 ms around each piece.
            let end = t + f64::from(piece.area()) / 131.0 / speed + 3.0 / speed;
            for x in piece.x..piece.right() {
                let pass = passes(x, t);
                assert!(
                    pass == passes(x, end) && pass == *first.get_or_insert(pass),
                    "column {x} from {now} of {pieces:?}"
                );
            }
            t = end;
        }
        waited
    }

    #[test]
    fn a_change_never_shows_in_part() {
        for area in [
            // The largest change of a layer in any design.
            Rect::new(0, 0, WIDTH, 218),
            Rect::new(0, 0, WIDTH, 120),
            Rect::new(0, 90, 140, HEIGHT - 90),
            Rect::new(200, 0, 80, HEIGHT),
            Rect::new(100, 100, 60, 48),
            Rect::new(0, 0, 14, 20),
            Rect::new(270, 0, 10, 20),
        ] {
            let pieces = pieces(&[area]);
            for now in 0..LINES * 4 {
                for speed in [0.97, 1.0] {
                    let waited = check(&pieces, f64::from(now) / 4.0, speed);
                    assert!(
                        waited < f64::from(LINES) * 1.3,
                        "{waited} lines for {area:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn waiting_for_a_wide_piece_takes_from_the_room() {
        // Just too much, because writing stops before the second piece.
        let pieces = pieces(&[
            Rect::new(3, 129, 2, 24),
            Rect::new(8, 68, 99, 47),
            Rect::new(23, 167, 246, 30),
            Rect::new(64, 11, 201, 225),
        ]);
        let behind = i32::from(pieces[0].right()) + FIRST + APART;
        assert!(!Repaint::new(pieces.into_iter()).fits(behind + LATE));
    }

    #[test]
    fn scattered_changes_never_show_in_part() {
        let mut seed = 99u32;
        let mut next = |n: i16| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((seed >> 8) as i16 & i16::MAX) % n
        };
        let mut fitted = 0;
        for _ in 0..3000 {
            let areas: Vec<_> = (0..1 + next(12))
                .map(|_| {
                    let (w, h) = match next(4) {
                        0 => (30, 30),
                        1 => (WIDTH, 60),
                        _ => (WIDTH, HEIGHT),
                    };
                    let (w, h) = (1 + next(w), 1 + next(h));
                    Rect::new(next(WIDTH - w + 1), next(HEIGHT - h + 1), w, h)
                })
                .collect();
            let pieces = pieces(&areas);
            let behind = i32::from(pieces[0].right()) + FIRST + APART;
            if Repaint::new(pieces.iter().copied()).fits(behind + LATE) {
                fitted += 1;
                for now in (0..LINES * 2).step_by(3) {
                    check(&pieces, f64::from(now) / 2.0, 1.0);
                }
            }
        }
        assert!(fitted > 500, "only {fitted} scenes fit");
    }

    #[cfg(feature = "fixtures")]
    #[test]
    fn a_new_layer_never_shows_in_part() {
        use crate::fixtures::{Rig, typical};
        for screen in 0..crate::SCREENS.len() as u8 {
            for (from, to) in (0..4).flat_map(|a| (0..4).map(move |b| (a, b))) {
                let mut model = typical();
                model.layer = from;
                let mut rig = Rig::new(screen, &model);
                model.layer = to;
                rig.ui.set_model(&model, rig.now);
                rig.ui.refresh(rig.now);
                let pieces: Vec<_> = rig.ui.pieces(STRIP_PIXELS).collect();
                // Some room is left for a panel that refreshes faster.
                for (now, speed) in (0..LINES * 4).flat_map(|n| [(n, 1.0), (n, 0.98)]) {
                    check(&pieces, f64::from(now) / 4.0, speed);
                }
            }
        }
    }

    #[test]
    fn a_bad_answer_never_waits_long() {
        for left in [0, 140, 270] {
            let area = Rect::new(left, 0, WIDTH - left, HEIGHT);
            let pieces = pieces(&[area]);
            for line in 0..=0xffff {
                for right in [left + 1, WIDTH] {
                    let mut job = Repaint::new(pieces.iter().copied());
                    for line in [line, 0xffff, 0, line] {
                        let wait = job.wait(line, right);
                        assert!((0..=LINES).contains(&wait), "{wait} lines at {line}");
                    }
                }
            }
        }
    }

    #[test]
    fn small_changes_hardly_wait() {
        let area = Rect::new(180, 100, 60, 48);
        let pieces = pieces(&[area]);
        let total: f64 = (0..LINES).map(|t| check(&pieces, f64::from(t), 1.0)).sum();
        assert!(
            total / f64::from(LINES) < 20.0,
            "{}",
            total / f64::from(LINES)
        );
    }

    #[test]
    fn the_line_follows_one_dummy_bit() {
        // Two reads from a real module, half a millisecond apart.
        assert_eq!(line(0x0047_7f80), 142);
        assert_eq!(line(0x004c_ff80), 153);
        assert_eq!(line(0x0000_ff80), 1);
    }
}
