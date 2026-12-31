//! A [`Scene`] is the whole picture as a flat list, back to front. It is
//! rebuilt from scratch every time and compared with the previous one, so a
//! screen never tracks what changed.

use core::ops::Range;

use crate::{
    Color, Command, Font, HEIGHT, Mask, Sprite, WIDTH,
    art::{Glyph, Palette, tint, tint_flipped, tint_forward},
    color::flat,
};

/// Most items one scene can hold.
pub const MAX_ITEMS: usize = 128;
/// Most touch targets one scene can hold.
pub const MAX_TARGETS: usize = 16;
const MAX_DIRTY: usize = 12;
/// Widest piece to paint at once. The refresh has to pass all of a piece
/// first, so wider ones wait longer, and narrower ones cost more commands.
const COLUMNS: i16 = 40;
/// What starting a row costs, in pixels.
const ROW: i16 = 16;
/// What starting an item costs, in pixels.
const ITEM: i16 = 24;
/// Longest text one item can hold, in bytes.
pub const MAX_TEXT: usize = 20;
/// Text of all items of one scene, in bytes. The busiest screens use about a
/// tenth of it; running out drops the text and counts as an overflow.
pub const TEXT_ARENA: usize = 768;
// `Kind::Text` keeps where its text is in a u16 and how long in a u8.
const _: () = assert!(TEXT_ARENA <= u16::MAX as usize && MAX_TEXT <= u8::MAX as usize);
// Room for many long texts in one scene.
const _: () = assert!(TEXT_ARENA >= 32 * MAX_TEXT);

/// A rectangle in panel pixels.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Rect {
    /// Left edge.
    pub x: i16,
    /// Top edge.
    pub y: i16,
    /// Width.
    pub w: i16,
    /// Height.
    pub h: i16,
}

impl Rect {
    /// The whole panel.
    pub const FULL: Self = Self::new(0, 0, WIDTH, HEIGHT);
    /// A rectangle from its corner and size.
    pub const fn new(x: i16, y: i16, w: i16, h: i16) -> Self {
        Self { x, y, w, h }
    }
    /// One past the right edge.
    pub const fn right(self) -> i16 {
        self.x + self.w
    }
    /// One past the bottom edge.
    pub const fn bottom(self) -> i16 {
        self.y + self.h
    }
    /// Whether nothing is inside.
    pub const fn is_empty(self) -> bool {
        self.w <= 0 || self.h <= 0
    }
    /// Whether the point is inside.
    pub const fn contains(self, x: i16, y: i16) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    /// The part inside `o` as well.
    pub fn clip(self, o: Self) -> Self {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        Self::new(
            x,
            y,
            self.right().min(o.right()) - x,
            self.bottom().min(o.bottom()) - y,
        )
    }
    pub(crate) fn union(self, o: Self) -> Self {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        Self::new(
            x,
            y,
            self.right().max(o.right()) - x,
            self.bottom().max(o.bottom()) - y,
        )
    }
    pub(crate) fn area(self) -> i32 {
        i32::from(self.w) * i32::from(self.h)
    }
}

/// What a tap on part of the screen means.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Target {
    /// Open the computer switcher. Holding it changes the screen design.
    Hosts,
    /// Lock the next layer. Holding it returns to the base layer.
    Layer,
    /// Lock this layer; tapping the locked layer returns to the base layer.
    Lock(u8),
    /// Switch to this computer, or pair one if the place is empty.
    Host(u8),
    /// Show this page of the switcher.
    Page(u8),
    /// Leave the switcher.
    Home,
    /// Dismiss the alert.
    Alert,
    /// Anything else a design wants to do.
    Send(Command),
}

/// Where text sits relative to its x position.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Align {
    /// Starts there.
    Left,
    /// Centred there.
    Center,
    /// Ends there.
    Right,
}

/// A rectangle with rounded corners, an outline, or both.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Round {
    /// Inside colour.
    pub fill: Option<Color>,
    /// Outline width and colour, inside the rectangle.
    pub line: Option<(u8, Color)>,
    /// Radii: top left, top right, bottom right, bottom left.
    pub radius: [u8; 4],
    /// Break the outline into dashes.
    pub dashed: bool,
}

#[derive(Clone, Debug)]
enum Kind {
    Fill(Color),
    Round(Round),
    Text {
        font: &'static Font,
        color: Color,
        /// Where in [`Scene::text`] the text is.
        start: u16,
        len: u8,
        spacing: i8,
        scale: u8,
        pen: i16,
        base: i16,
    },
    Mask {
        mask: &'static Mask,
        color: Color,
        flip: bool,
    },
    Sprite {
        sprite: &'static Sprite,
        palette: Palette,
        scale: u8,
        flip: bool,
    },
}

#[derive(Clone, Debug)]
struct Item {
    /// Ink bounds, clipped to the clip rectangle at the time.
    area: Rect,
    /// Unclipped origin and size, for art and rounded corners.
    full: Rect,
    kind: Kind,
}

/// FNV-1a, so the previous scene costs 12 bytes an item instead of 48.
struct Digest(u32);
impl Digest {
    fn add(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0 ^ u32::from(*b)).wrapping_mul(0x0100_0193);
        }
    }
    fn num(&mut self, n: u32) {
        self.add(&n.to_le_bytes());
    }
}

impl Item {
    /// This item's text, from the scene's `text`.
    fn text<'a>(&self, text: &'a str) -> &'a str {
        match self.kind {
            Kind::Text { start, len, .. } => &text[usize::from(start)..][..usize::from(len)],
            _ => "",
        }
    }

    fn digest(&self, text: &str) -> u32 {
        let mut d = Digest(0x811c_9dc5);
        for v in [self.full.x, self.full.y, self.full.w, self.full.h] {
            d.add(&v.to_le_bytes());
        }
        let addr = |p: usize| p as u32;
        match &self.kind {
            Kind::Fill(c) => {
                d.num(1);
                d.num(u32::from(c.0));
            }
            Kind::Round(r) => {
                d.num(2 + u32::from(r.dashed) * 16);
                d.num(r.fill.map_or(1 << 16, |c| u32::from(c.0)));
                d.num(
                    r.line
                        .map_or(1 << 31, |(w, c)| u32::from(w) << 16 | u32::from(c.0)),
                );
                d.add(&r.radius);
            }
            Kind::Text {
                font,
                color,
                spacing,
                scale,
                pen,
                base,
                ..
            } => {
                d.num(3);
                d.num(addr(core::ptr::from_ref(*font).addr()));
                d.num(u32::from(color.0));
                d.add(self.text(text).as_bytes());
                d.add(&[*spacing as u8, *scale]);
                d.num((*pen as u16 as u32) << 16 | *base as u16 as u32);
            }
            Kind::Mask { mask, color, flip } => {
                d.num(4 + u32::from(*flip) * 16);
                d.num(addr(core::ptr::from_ref(*mask).addr()));
                d.num(u32::from(color.0));
            }
            Kind::Sprite {
                sprite,
                palette,
                scale,
                flip,
            } => {
                d.num(5 + u32::from(*flip) * 16);
                d.num(addr(core::ptr::from_ref(*sprite).addr()));
                d.num(addr(palette.as_ptr().addr()));
                d.num(u32::from(*scale));
            }
        }
        d.0
    }

    fn opaque(&self) -> bool {
        matches!(self.kind, Kind::Fill(_))
    }

    /// Rows of `area` where this item unconditionally overwrites every pixel
    /// across `area.x..area.right()`.
    fn opaque_rows(&self, area: Rect) -> Range<i16> {
        if self.area.x > area.x || self.area.right() < area.right() {
            return 0..0;
        }
        match &self.kind {
            Kind::Fill(_) => {
                let ink = self.area.clip(area);
                ink.y..ink.bottom()
            }
            Kind::Round(r) if r.fill.is_some() => {
                let f = self.full;
                if f.x > area.x || f.right() < area.right() {
                    return 0..0;
                }
                let cap = f.w.min(f.h) / 2;
                let rad = r.radius.map(|v| i16::from(v).min(cap));
                let top_l = if area.x - f.x >= rad[0] { 0 } else { rad[0] };
                let top_r = if f.right() - area.right() >= rad[1] {
                    0
                } else {
                    rad[1]
                };
                let bot_r = if f.right() - area.right() >= rad[2] {
                    0
                } else {
                    rad[2]
                };
                let bot_l = if area.x - f.x >= rad[3] { 0 } else { rad[3] };
                let y0 = (f.y + top_l.max(top_r)).max(self.area.y).max(area.y);
                let y1 = (f.bottom() - bot_l.max(bot_r))
                    .min(self.area.bottom())
                    .min(area.bottom());
                if y0 < y1 { y0..y1 } else { 0..0 }
            }
            _ => 0..0,
        }
    }

    /// Row work estimate in `Scene::paint` for `ink` inside `area`.
    fn row_cost(&self, ink: Rect) -> i16 {
        match &self.kind {
            Kind::Fill(_) => ink.w / 8 + 4,
            Kind::Round(r) => {
                let f = self.full;
                let cap = f.w.min(f.h) / 2;
                let rad = r.radius.map(|v| i16::from(v).min(cap));
                let curved = ink.x - f.x < rad[0].max(rad[3])
                    || f.right() - ink.right() < rad[1].max(rad[2]);
                if !curved && !r.dashed {
                    ink.w / 8 + 4
                } else {
                    ink.w + ROW
                }
            }
            _ => ink.w + ROW,
        }
    }

    /// Lays this item over `band`, all of it inside the item, where `out`
    /// holds the pixels of `area` row by row. Shows what [`Item::row`] does,
    /// without starting over on every row.
    fn band(&self, text: &str, band: Rect, area: Rect, out: &mut [Color]) {
        match &self.kind {
            Kind::Fill(c) => fill_band(*c, band, area, out),
            Kind::Round(r) => round_band(self.full, r, band, area, out),
            Kind::Text {
                font,
                color,
                spacing,
                scale,
                pen,
                base,
                ..
            } => text_band(
                font,
                self.text(text),
                *color,
                *spacing,
                *scale,
                *pen,
                *base,
                band,
                area,
                out,
            ),
            Kind::Mask { mask, color, flip } => {
                mask_band(self.full, mask, *color, *flip, band, area, out)
            }
            Kind::Sprite {
                sprite,
                palette,
                scale,
                flip,
            } => sprite_band(self.full, sprite, palette, *scale, *flip, band, area, out),
        }
    }

    /// Lays this item over `out`, the pixels `x0..` of row `y`.
    fn row(&self, text: &str, y: i16, x0: i16, out: &mut [Color]) {
        let from = self.area.x.max(x0);
        let to = self.area.right().min(x0 + out.len() as i16);
        if from >= to {
            return;
        }
        let out = &mut out[(from - x0) as usize..(to - x0) as usize];
        let f = self.full;
        match &self.kind {
            Kind::Fill(c) => flat(out, *c),
            Kind::Round(r) => round_row(f, r, y, from, out),
            Kind::Mask { mask, color, flip } => {
                let stride = usize::from(mask.w).div_ceil(2);
                let bits = &mask.bits[(y - f.y) as usize * stride..][..stride];
                let x = from - f.x;
                let x = if *flip { f.w - 1 - x } else { x };
                tint(bits, x as usize, *flip, *color, out);
            }
            Kind::Sprite {
                sprite,
                palette,
                scale,
                flip,
            } => {
                let s = i16::from(*scale);
                let cells = sprite.rows[((y - f.y) / s) as usize].as_bytes();
                // One art pixel at a time; the first may be cut off.
                let mut out = out;
                let mut x = from - f.x;
                while !out.is_empty() {
                    let cell = x / s;
                    let n = (((cell + 1) * s - x) as usize).min(out.len());
                    let (run, rest) = core::mem::take(&mut out).split_at_mut(n);
                    let i = if *flip {
                        cells.len() - 1 - cell as usize
                    } else {
                        cell as usize
                    };
                    if let Some((_, c)) = palette.iter().find(|p| p.0 == cells[i]) {
                        flat(run, *c);
                    }
                    out = rest;
                    x += n as i16;
                }
            }
            Kind::Text {
                font,
                color,
                spacing,
                scale,
                pen,
                base,
                ..
            } => {
                let s = i32::from(*scale);
                let mut at = i32::from(*pen) * 16;
                for c in self.text(text).bytes() {
                    let Some(g) = font.glyph(c) else { continue };
                    let left = ((at + 8) >> 4) as i16 + i16::from(g.x) * s as i16;
                    at += i32::from(g.advance) * s + i32::from(*spacing) * 16;
                    glyph_row(font, g, *color, left, *base, s as i16, y, from, out);
                    if left > to {
                        break;
                    }
                }
            }
        }
    }
}

fn fill_band(c: Color, band: Rect, area: Rect, out: &mut [Color]) {
    let stride = area.w as usize;
    let y0 = (band.y - area.y) as usize;
    let h = band.h as usize;
    let slice = &mut out[y0 * stride..(y0 + h) * stride];
    let w = band.w as usize;
    if w == stride {
        flat(slice, c);
    } else {
        let dx = (band.x - area.x) as usize;
        for row in slice.chunks_exact_mut(stride) {
            flat(&mut row[dx..dx + w], c);
        }
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn text_band(
    font: &Font,
    text: &str,
    color: Color,
    spacing: i8,
    scale: u8,
    pen: i16,
    base: i16,
    band: Rect,
    area: Rect,
    out: &mut [Color],
) {
    let stride = area.w as usize;
    let s = i32::from(scale);
    let step = i32::from(spacing) * 16;
    let mut at = i32::from(pen) * 16;
    for c in text.bytes() {
        let Some(g) = font.glyph(c) else { continue };
        let left = ((at + 8) >> 4) as i16 + i16::from(g.x) * s as i16;
        at += i32::from(g.advance) * s + step;
        if left > band.right() {
            break;
        }
        if left + i16::from(g.w) * s as i16 <= band.x {
            continue;
        }
        let top = base - i16::from(g.top) * s as i16;
        let end = top + i16::from(g.h) * s as i16;
        let y0 = top.max(band.y);
        let y1 = end.min(band.bottom());
        if y0 >= y1 {
            continue;
        }
        if font.mono {
            mono_glyph(font, g, (left, top), s as i16, band, |y, x, end| {
                let off = (y - area.y) as usize * stride + (x - area.x) as usize;
                flat(&mut out[off..off + (end - x) as usize], color);
            });
            continue;
        }
        if scale == 1 {
            let from = left.max(band.x);
            let to = (left + i16::from(g.w)).min(band.right());
            let gx = (from - left) as usize;
            let dx = (from - area.x) as usize;
            let len = (to - from) as usize;
            let gstride = usize::from(g.w).div_ceil(2);
            let gy0 = (y0 - top) as usize;
            let rows = (y1 - y0) as usize;
            let gbits = &font.bits[g.offset as usize + gy0 * gstride..][..rows * gstride];
            let dst = &mut out[(y0 - area.y) as usize * stride..(y1 - area.y) as usize * stride];
            for (row, rbits) in dst
                .chunks_exact_mut(stride)
                .zip(gbits.chunks_exact(gstride))
            {
                tint_forward(rbits, gx, color, &mut row[dx..dx + len]);
            }
            continue;
        }
        let dx = (band.x - area.x) as usize;
        let bw = band.w as usize;
        let dst = &mut out[(y0 - area.y) as usize * stride..(y1 - area.y) as usize * stride];
        for (y, row) in (y0..y1).zip(dst.chunks_exact_mut(stride)) {
            glyph_row(
                font,
                g,
                color,
                left,
                base,
                s as i16,
                y,
                band.x,
                &mut row[dx..dx + bw],
            );
        }
    }
}

#[inline(never)]
fn mask_band(
    f: Rect,
    mask: &Mask,
    color: Color,
    flip: bool,
    band: Rect,
    area: Rect,
    out: &mut [Color],
) {
    let stride = area.w as usize;
    let dx = (band.x - area.x) as usize;
    let bw = band.w as usize;
    let mstride = usize::from(mask.w).div_ceil(2);
    let my0 = (band.y - f.y) as usize;
    let rows = band.h as usize;
    let mbits = &mask.bits[my0 * mstride..][..rows * mstride];
    let dst =
        &mut out[(band.y - area.y) as usize * stride..(band.bottom() - area.y) as usize * stride];
    let x = band.x - f.x;
    if flip {
        let fx = (f.w - 1 - x) as usize;
        for (row, rbits) in dst
            .chunks_exact_mut(stride)
            .zip(mbits.chunks_exact(mstride))
        {
            tint_flipped(rbits, fx, color, &mut row[dx..dx + bw]);
        }
    } else {
        let fx = x as usize;
        for (row, rbits) in dst
            .chunks_exact_mut(stride)
            .zip(mbits.chunks_exact(mstride))
        {
            tint_forward(rbits, fx, color, &mut row[dx..dx + bw]);
        }
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn sprite_band(
    f: Rect,
    sprite: &Sprite,
    palette: Palette,
    scale: u8,
    flip: bool,
    band: Rect,
    area: Rect,
    out: &mut [Color],
) {
    let s = i16::from(scale);
    let stride = area.w as usize;
    let cells_x = |from: i16, to: i16, n: usize| {
        let end = ((to + s - 1) / s).min(n as i16);
        (from.max(0) / s, end)
    };
    let (above, below) = cells_x(band.y - f.y, band.bottom() - f.y, sprite.rows.len());
    let (first, last) = cells_x(band.x - f.x, band.right() - f.x, sprite.rows[0].len());
    for sy in above..below {
        let cells = sprite.rows[sy as usize].as_bytes();
        let y0 = (f.y + sy * s).max(band.y);
        let y1 = (f.y + (sy + 1) * s).min(band.bottom());
        let dst = &mut out[(y0 - area.y) as usize * stride..(y1 - area.y) as usize * stride];
        for cell in first..last {
            let i = if flip {
                cells.len() - 1 - cell as usize
            } else {
                cell as usize
            };
            let Some((_, c)) = palette.iter().find(|p| p.0 == cells[i]) else {
                continue;
            };
            let rx0 = (f.x + cell * s).max(band.x);
            let rx1 = (f.x + (cell + 1) * s).min(band.right());
            let dx = (rx0 - area.x) as usize;
            let len = (rx1 - rx0) as usize;
            for row in dst.chunks_exact_mut(stride) {
                flat(&mut row[dx..dx + len], *c);
            }
        }
    }
}

/// Calls `run` with the row, left and right edge of every run of ink
/// inside `band`.
#[inline(always)]
fn mono_glyph(
    font: &Font,
    g: &Glyph,
    (left, top): (i16, i16),
    s: i16,
    band: Rect,
    mut run: impl FnMut(i16, i16, i16),
) {
    let stride = font.stride(g);
    let bits = &font.bits[g.offset as usize..][..stride * usize::from(g.h)];
    // The cells that touch the band; the first and last may be cut off.
    let cells = |from: i16, to: i16, n: u8| {
        let end = (to + s - 1).div_euclid(s).min(i16::from(n));
        (from.max(0) / s, end)
    };
    let (first, last) = cells(band.x - left, band.right() - left, g.w);
    let (above, below) = cells(band.y - top, band.bottom() - top, g.h);
    for gy in above..below {
        let row = &bits[gy as usize * stride..][..stride];
        let ink = |x: i16| row[x as usize / 8] & (0x80 >> (x & 7)) != 0;
        let y = top + gy * s;
        let rows = y.max(band.y)..(y + s).min(band.bottom());
        let mut x = first;
        while x < last {
            let from = x;
            while x < last && ink(x) {
                x += 1;
            }
            if x > from {
                let (from, to) = (left + from * s, left + x * s);
                for y in rows.clone() {
                    run(y, from.max(band.x), to.min(band.right()));
                }
            }
            x += 1;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn glyph_row(
    font: &Font,
    g: &Glyph,
    color: Color,
    left: i16,
    base: i16,
    s: i16,
    y: i16,
    x0: i16,
    out: &mut [Color],
) {
    let top = base - i16::from(g.top) * s;
    if y < top || y >= top + i16::from(g.h) * s {
        return;
    }
    let gy = ((y - top) / s) as usize;
    let from = left.max(x0);
    let to = (left + i16::from(g.w) * s).min(x0 + out.len() as i16);
    if from >= to {
        return;
    }
    let out = &mut out[(from - x0) as usize..(to - x0) as usize];
    let stride = font.stride(g);
    let bits = &font.bits[g.offset as usize + gy * stride..][..stride];
    if !font.mono && s == 1 {
        return tint(bits, (from - left) as usize, false, color, out);
    }
    // One font pixel at a time; the first may be cut off.
    let mut out = out;
    let mut x = from - left;
    while !out.is_empty() {
        let cell = (x / s) as usize;
        let n = (((cell as i16 + 1) * s - x) as usize).min(out.len());
        let (run, rest) = core::mem::take(&mut out).split_at_mut(n);
        if !font.mono {
            for px in run {
                tint(bits, cell, false, color, core::slice::from_mut(px));
            }
        } else if bits[cell / 8] & (0x80 >> (cell & 7)) != 0 {
            flat(run, color);
        }
        out = rest;
        x += n as i16;
    }
}

/// Left and right edge of a rounded rectangle on row `y`, in 1/16 pixels.
/// Only columns `x..to` matter; a corner outside them counts as square.
fn edges(f: Rect, radius: [i16; 4], y: i16, x: i16, to: i16) -> Option<(i32, i32)> {
    if y < f.y || y >= f.bottom() || f.w <= 0 {
        return None;
    }
    let inset = |top: i16, bottom: i16, beyond: i16| {
        let (r, d) = if y - f.y < top {
            (top, y - f.y)
        } else if f.bottom() - 1 - y < bottom {
            (bottom, f.bottom() - 1 - y)
        } else {
            return 0;
        };
        if beyond >= r {
            return 0;
        }
        // Distance from the circle's centre to the middle of the row.
        let (r16, d16) = (i32::from(r) * 16, i32::from(r - d) * 16 - 8);
        r16 - ((r16 * r16 - d16 * d16).max(0) as u32).isqrt() as i32
    };
    Some((
        i32::from(f.x) * 16 + inset(radius[0], radius[3], x - f.x),
        i32::from(f.right()) * 16 - inset(radius[1], radius[2], f.right() - to),
    ))
}

/// How much of pixel `x` lies between two 1/16 edges, of 32.
#[inline(always)]
fn cover(x: i32, e: Option<(i32, i32)>) -> u32 {
    e.map_or(0, |(l, r)| {
        ((r.min(x * 16 + 16) - l.max(x * 16)).clamp(0, 16) * 2) as u32
    })
}

/// The part of `len` pixels from pixel `from` that lies wholly between two
/// edges, and the part that lies there at all.
fn spans(e: Option<(i32, i32)>, from: i16, len: usize) -> [Range<usize>; 2] {
    let Some((l, r)) = e else { return [0..0, 0..0] };
    let at = |x: i32| (x - i32::from(from)).clamp(0, len as i32) as usize;
    let (a, b) = (at((l + 15) >> 4), at(r >> 4));
    let (c, d) = (at(l >> 4), at((r + 15) >> 4));
    [a..b.max(a), c..d.max(c)]
}

fn round_row(f: Rect, r: &Round, y: i16, from: i16, out: &mut [Color]) {
    let cap = f.w.min(f.h) / 2;
    let radius = r.radius.map(|v| i16::from(v).min(cap));
    let line = r.line.filter(|(w, _)| *w > 0);
    let w = line.map_or(0, |(w, _)| i16::from(w));
    let inner = Rect::new(f.x + w, f.y + w, f.w - 2 * w, f.h - 2 * w);
    let inner_radius = radius.map(|v| (v - w).max(0));
    round_row_with(f, r, radius, line, inner, inner_radius, y, from, out);
}

#[allow(clippy::too_many_arguments)]
fn round_row_with(
    f: Rect,
    r: &Round,
    radius: [i16; 4],
    line: Option<(u8, Color)>,
    inner: Rect,
    inner_radius: [i16; 4],
    y: i16,
    from: i16,
    out: &mut [Color],
) {
    let to = from + out.len() as i16;
    let outer = edges(f, radius, y, from, to);
    let [full, any] = spans(outer, from, out.len());
    if let Some(c) = r.fill {
        let packed = c.pack();
        flat(&mut out[full.clone()], c);
        for i in (any.start..full.start).chain(full.end..any.end) {
            out[i] = out[i].mix_packed(packed, cover(i32::from(from) + i as i32, outer));
        }
    }
    let Some((w, line_color)) = line else { return };
    let w = i16::from(w);
    let inside = edges(inner, inner_radius, y, from, to);
    let level = y < f.y + w || y >= f.bottom() - w;
    let dash = |v: i16| (v as u32 % 13) < 8;
    let [hole, near] = spans(inside, from, out.len());
    // No outline inside the inner edge, and all of it between the edges.
    let sides = if near.is_empty() {
        [any, 0..0]
    } else {
        [any.start..hole.start, hole.end.max(any.start)..any.end]
    };
    let packed_line = line_color.pack();
    for side in sides {
        let solid = if r.dashed {
            side.end..side.end
        } else if side.start < near.start || near.is_empty() {
            full.start.max(side.start)..full.end.min(if near.is_empty() {
                side.end
            } else {
                near.start
            })
        } else {
            near.end.max(full.start)..full.end.min(side.end)
        };
        let solid = if solid.is_empty() {
            side.end..side.end
        } else {
            solid
        };
        flat(&mut out[solid.clone()], line_color);
        for i in (side.start..solid.start).chain(solid.end..side.end) {
            let x = from + i as i16;
            let (o, n) = (cover(i32::from(x), outer), cover(i32::from(x), inside));
            if o > n && (!r.dashed || dash(if level { x - f.x } else { y - f.y })) {
                out[i] = out[i].mix_packed(packed_line, o - n);
            }
        }
    }
}

/// Paints a straight horizontal border band (`top_r == 0` or `bot_r == 0`)
/// where every pixel in `band` lies inside the outer edge and outside `inner`.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn round_level_band(
    f: Rect,
    r: &Round,
    line_color: Color,
    band_x: i16,
    bw: usize,
    dx: usize,
    stride: usize,
    rows: &mut [Color],
) {
    if !r.dashed {
        if bw == stride {
            flat(rows, line_color);
        } else {
            for row in rows.chunks_exact_mut(stride) {
                flat(&mut row[dx..dx + bw], line_color);
            }
        }
        return;
    }
    for row in rows.chunks_exact_mut(stride) {
        let slice = &mut row[dx..dx + bw];
        let mut d = ((band_x - f.x) as u32) % 13;
        for px in slice {
            if d < 8 {
                *px = line_color;
            } else if let Some(c) = r.fill {
                *px = c;
            }
            d += 1;
            if d == 13 {
                d = 0;
            }
        }
    }
}

#[inline(never)]
fn round_band(f: Rect, r: &Round, band: Rect, area: Rect, out: &mut [Color]) {
    let cap = f.w.min(f.h) / 2;
    let radius = r.radius.map(|v| i16::from(v).min(cap));
    let line = r.line.filter(|(w, _)| *w > 0);
    let w = line.map_or(0, |(w, _)| i16::from(w));
    let inner = Rect::new(f.x + w, f.y + w, f.w - 2 * w, f.h - 2 * w);
    let inner_radius = radius.map(|v| (v - w).max(0));
    let stride = area.w as usize;
    let dx = (band.x - area.x) as usize;
    let bw = band.w as usize;

    if line.is_some() && inner.is_empty() {
        let rows = &mut out
            [(band.y - area.y) as usize * stride..(band.bottom() - area.y) as usize * stride];
        for (y, row) in (band.y..band.bottom()).zip(rows.chunks_exact_mut(stride)) {
            round_row_with(
                f,
                r,
                radius,
                line,
                inner,
                inner_radius,
                y,
                band.x,
                &mut row[dx..dx + bw],
            );
        }
        return;
    }

    let top_r = (if band.x - f.x < radius[0] {
        radius[0]
    } else {
        0
    })
    .max(if f.right() - band.right() < radius[1] {
        radius[1]
    } else {
        0
    });
    let bot_r = (if band.x - f.x < radius[3] {
        radius[3]
    } else {
        0
    })
    .max(if f.right() - band.right() < radius[2] {
        radius[2]
    } else {
        0
    });

    let top_end = (f.y + top_r.max(w)).min(band.bottom()).max(band.y);
    let bot_start = (f.bottom() - bot_r.max(w)).max(top_end).min(band.bottom());

    // Top region: curved corners or straight horizontal top border.
    if band.y < top_end {
        let rows =
            &mut out[(band.y - area.y) as usize * stride..(top_end - area.y) as usize * stride];
        if top_r == 0
            && let Some((_, line_color)) = line
        {
            round_level_band(f, r, line_color, band.x, bw, dx, stride, rows);
        } else {
            for (y, row) in (band.y..top_end).zip(rows.chunks_exact_mut(stride)) {
                round_row_with(
                    f,
                    r,
                    radius,
                    line,
                    inner,
                    inner_radius,
                    y,
                    band.x,
                    &mut row[dx..dx + bw],
                );
            }
        }
    }

    // Straight vertical middle region: exact integer edges, no corner math.
    if top_end < bot_start {
        let left_end = if line.is_some() {
            (inner.x - band.x).clamp(0, band.w) as usize
        } else {
            0
        };
        let right_start = if line.is_some() {
            (inner.right() - band.x).clamp(left_end as i16, band.w) as usize
        } else {
            bw
        };
        let has_left = left_end > 0;
        let has_right = right_start < bw;
        let rows =
            &mut out[(top_end - area.y) as usize * stride..(bot_start - area.y) as usize * stride];
        if !has_left && !has_right {
            if let Some(c) = r.fill {
                if bw == stride {
                    flat(rows, c);
                } else {
                    for row in rows.chunks_exact_mut(stride) {
                        flat(&mut row[dx..dx + bw], c);
                    }
                }
            }
        } else if let Some((_, line_color)) = line {
            if !r.dashed {
                for row in rows.chunks_exact_mut(stride) {
                    let s = &mut row[dx..dx + bw];
                    if has_left {
                        flat(&mut s[..left_end], line_color);
                    }
                    if let Some(c) = r.fill {
                        flat(&mut s[left_end..right_start], c);
                    }
                    if has_right {
                        flat(&mut s[right_start..], line_color);
                    }
                }
            } else {
                let mut d = ((top_end - f.y) as u32) % 13;
                for row in rows.chunks_exact_mut(stride) {
                    let s = &mut row[dx..dx + bw];
                    if d < 8 {
                        if has_left {
                            flat(&mut s[..left_end], line_color);
                        }
                        if let Some(c) = r.fill {
                            flat(&mut s[left_end..right_start], c);
                        }
                        if has_right {
                            flat(&mut s[right_start..], line_color);
                        }
                    } else if let Some(c) = r.fill {
                        flat(s, c);
                    }
                    d += 1;
                    if d == 13 {
                        d = 0;
                    }
                }
            }
        }
    }

    // Bottom region: curved corners or straight horizontal bottom border.
    if bot_start < band.bottom() {
        let rows = &mut out
            [(bot_start - area.y) as usize * stride..(band.bottom() - area.y) as usize * stride];
        if bot_r == 0
            && let Some((_, line_color)) = line
        {
            round_level_band(f, r, line_color, band.x, bw, dx, stride, rows);
        } else {
            for (y, row) in (bot_start..band.bottom()).zip(rows.chunks_exact_mut(stride)) {
                round_row_with(
                    f,
                    r,
                    radius,
                    line,
                    inner,
                    inner_radius,
                    y,
                    band.x,
                    &mut row[dx..dx + bw],
                );
            }
        }
    }
}

/// The items that touch one rectangle.
pub(crate) struct Picked([u32; MAX_ITEMS.div_ceil(32)]);

impl Picked {
    /// Bottom item first.
    fn iter(&self) -> impl Iterator<Item = usize> {
        self.0.iter().enumerate().flat_map(|(i, word)| {
            let mut left = *word;
            core::iter::from_fn(move || {
                let bit = (left != 0).then(|| left.trailing_zeros() as usize)?;
                left &= left - 1;
                Some(i * 32 + bit)
            })
        })
    }
}

/// Bitmask over the rows of one strip (`0..area.h`, at most `HEIGHT`).
#[derive(Clone, Copy)]
struct RowMask([u32; (HEIGHT as usize).div_ceil(32)]);

impl RowMask {
    const EMPTY: Self = Self([0; (HEIGHT as usize).div_ceil(32)]);

    fn set_range(&mut self, from: usize, to: usize) {
        let mut i = from;
        while i < to {
            let word = i / 32;
            let bit = i % 32;
            let n = (to - i).min(32 - bit);
            let bits = if n == 32 {
                u32::MAX
            } else {
                ((1u32 << n) - 1) << bit
            };
            self.0[word] |= bits;
            i += n;
        }
    }

    /// Next maximal run `r0..r1` of unset bits inside `from..to`.
    fn next_clear(&self, mut from: usize, to: usize) -> Option<Range<usize>> {
        while from < to {
            let word = from / 32;
            let bit = from % 32;
            let avail = (to - from).min(32 - bit);
            let mask = if avail == 32 {
                u32::MAX
            } else {
                (1u32 << avail) - 1
            };
            let bits = (self.0[word] >> bit) & mask;
            if bits == mask {
                from += avail;
            } else {
                from += bits.trailing_ones() as usize;
                break;
            }
        }
        if from >= to {
            return None;
        }
        let start = from;
        while from < to {
            let word = from / 32;
            let bit = from % 32;
            let avail = (to - from).min(32 - bit);
            let mask = if avail == 32 {
                u32::MAX
            } else {
                (1u32 << avail) - 1
            };
            let bits = (self.0[word] >> bit) & mask;
            if bits == 0 {
                from += avail;
            } else {
                from += bits.trailing_zeros() as usize;
                break;
            }
        }
        Some(start..from)
    }
}

/// The picture being described. Later items cover earlier ones.
pub struct Scene {
    items: heapless::Vec<Item, MAX_ITEMS>,
    /// The text of every text item, one after another.
    text: heapless::String<TEXT_ARENA>,
    targets: heapless::Vec<(Rect, Target), MAX_TARGETS>,
    clip: Rect,
    overflow: bool,
}

impl Default for Scene {
    fn default() -> Self {
        Self::new()
    }
}

impl Scene {
    /// An empty scene.
    pub const fn new() -> Self {
        Self {
            items: heapless::Vec::new(),
            text: heapless::String::new(),
            targets: heapless::Vec::new(),
            clip: Rect::FULL,
            overflow: false,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.items.clear();
        self.text.clear();
        self.targets.clear();
        self.clip = Rect::FULL;
        self.overflow = false;
    }

    fn push(&mut self, ink: Rect, full: Rect, kind: Kind) {
        let area = ink.clip(self.clip).clip(Rect::FULL);
        if !area.is_empty() && self.items.push(Item { area, full, kind }).is_err() {
            self.overflow = true;
        }
    }

    /// Draws whatever `f` adds only inside `area`.
    pub fn clipped(&mut self, area: Rect, f: impl FnOnce(&mut Self)) {
        let old = self.clip;
        self.clip = old.clip(area);
        f(self);
        self.clip = old;
    }

    /// Fills the whole panel.
    pub fn background(&mut self, color: Color) {
        self.fill(Rect::FULL, color);
    }

    /// A plain rectangle.
    pub fn fill(&mut self, r: Rect, color: Color) {
        self.push(r, r, Kind::Fill(color));
    }

    /// A rectangle with rounded corners, an outline, or both.
    pub fn round(&mut self, r: Rect, style: Round) {
        self.push(r, r, Kind::Round(style));
    }

    /// One line of text with its baseline at `y`. Returns its width.
    pub fn text(
        &mut self,
        font: &'static Font,
        (x, y): (i16, i16),
        align: Align,
        color: Color,
        text: &str,
    ) -> i16 {
        self.text_with(font, (x, y), align, color, text, 0, 1)
    }

    /// [`Scene::text`] with extra pixels between characters and, for pixel
    /// fonts, a whole-number scale.
    #[allow(clippy::too_many_arguments)]
    pub fn text_with(
        &mut self,
        font: &'static Font,
        (x, y): (i16, i16),
        align: Align,
        color: Color,
        text: &str,
        spacing: i8,
        scale: u8,
    ) -> i16 {
        if scale == 0 {
            return 0;
        }
        // As much as one item holds, ending between characters.
        let mut cut = text.len().min(MAX_TEXT);
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        let overflowed = cut < text.len();
        if overflowed {
            self.overflow = true;
        }
        let kept = &text[..cut];
        let s = i32::from(scale);
        let step = i32::from(spacing) * 16;
        // Measure relative to 0 so width and ink bounds take one pass when
        // the text fits in `MAX_TEXT`.
        let (mut at, mut rel_ink) = (0i32, None::<Rect>);
        for c in kept.bytes() {
            let Some(g) = font.glyph(c) else { continue };
            let left = ((at + 8) >> 4) as i16 + i16::from(g.x) * s as i16;
            at += i32::from(g.advance) * s + step;
            if g.w != 0 {
                let r = Rect::new(
                    left,
                    y - i16::from(g.top) * s as i16,
                    i16::from(g.w) * s as i16,
                    i16::from(g.h) * s as i16,
                );
                rel_ink = Some(rel_ink.map_or(r, |i| i.union(r)));
            }
        }
        let mut total = at;
        if overflowed {
            for c in text[cut..].bytes() {
                if let Some(g) = font.glyph(c) {
                    total += i32::from(g.advance) * s + step;
                }
            }
        }
        if total != 0 {
            total -= step;
        }
        let width = ((total + 8) >> 4) as i16;
        let pen = match align {
            Align::Left => x,
            Align::Center => x - width / 2,
            Align::Right => x - width,
        };
        if let Some(mut ink) = rel_ink {
            ink.x += pen;
            self.push_text(ink, kept, |start, len| Kind::Text {
                font,
                color,
                start,
                len,
                spacing,
                scale,
                pen,
                base: y,
            });
        }
        width
    }

    /// [`Self::push`] for an item whose text goes in [`Self::text`].
    fn push_text(&mut self, ink: Rect, text: &str, kind: impl FnOnce(u16, u8) -> Kind) {
        let area = ink.clip(self.clip).clip(Rect::FULL);
        if area.is_empty() {
            return;
        }
        let start = self.text.len();
        if self.items.is_full() || self.text.push_str(text).is_err() {
            self.overflow = true;
            return;
        }
        let item = Item {
            area,
            full: ink,
            kind: kind(start as u16, text.len() as u8),
        };
        let _ = self.items.push(item);
    }

    /// Text in the first of `fonts` that fits `max` pixels, cut short with
    /// `..` if even the last does not. Returns its width.
    pub fn text_fit(
        &mut self,
        fonts: &[&'static Font],
        max: i16,
        at: (i16, i16),
        align: Align,
        color: Color,
        text: &str,
    ) -> i16 {
        self.text_fit_with(fonts, max, at, align, color, text, 0, 1)
    }

    /// [`Scene::text_fit`] with the spacing and scale of [`Scene::text_with`].
    #[allow(clippy::too_many_arguments)]
    pub fn text_fit_with(
        &mut self,
        fonts: &[&'static Font],
        max: i16,
        at: (i16, i16),
        align: Align,
        color: Color,
        text: &str,
        spacing: i8,
        scale: u8,
    ) -> i16 {
        if let Some(font) = fonts.iter().find(|f| {
            f.width_if_has(text, spacing, scale)
                .is_some_and(|w| w <= max)
        }) {
            return self.text_with(font, at, align, color, text, spacing, scale);
        }
        let can = |f: &&&Font| f.has(text) && f.has("..");
        let Some(&last) = fonts.iter().rev().find(can).or(fonts.last()) else {
            return 0;
        };
        if last.width("..", spacing, scale) > max {
            return 0;
        }
        let mut cut = heapless::String::<MAX_TEXT>::new();
        for c in text.chars() {
            let mut next = cut.clone();
            if next.push(c).is_err()
                || next.push_str("..").is_err()
                || last.width(&next, spacing, scale) > max
            {
                break;
            }
            let _ = cut.push(c);
        }
        let _ = cut.push_str("..");
        self.text_with(last, at, align, color, &cut, spacing, scale)
    }

    /// Soft-edged art in one colour, optionally mirrored.
    pub fn mask(&mut self, mask: &'static Mask, (x, y): (i16, i16), color: Color, flip: bool) {
        let r = Rect::new(x, y, mask.w as i16, mask.h as i16);
        self.push(r, r, Kind::Mask { mask, color, flip });
    }

    /// Pixel art at a whole-number scale, optionally mirrored.
    pub fn sprite(
        &mut self,
        sprite: &'static Sprite,
        palette: Palette,
        (x, y): (i16, i16),
        scale: u8,
        flip: bool,
    ) {
        if scale == 0 {
            return;
        }
        let s = i16::from(scale);
        let r = Rect::new(x, y, sprite.w() * s, sprite.h() * s);
        self.push(
            r,
            r,
            Kind::Sprite {
                sprite,
                palette,
                scale,
                flip,
            },
        );
    }

    /// Makes an area react to touch. Later targets lie on top.
    pub fn touch(&mut self, r: Rect, target: Target) {
        if self.targets.push((r, target)).is_err() {
            self.overflow = true;
        }
    }

    /// The target under a point.
    pub fn hit(&self, x: i16, y: i16) -> Option<Target> {
        self.targets
            .iter()
            .rev()
            .find(|(r, _)| r.contains(x, y))
            .map(|(_, t)| *t)
    }

    /// Every touch target, bottom first.
    pub fn targets(&self) -> &[(Rect, Target)] {
        &self.targets
    }

    /// Every piece of text with its ink bounds, for layout tests.
    pub fn texts(&self) -> impl Iterator<Item = (Rect, &str)> {
        self.items.iter().filter_map(|i| match &i.kind {
            Kind::Text { .. } => Some((i.full, i.text(&self.text))),
            _ => None,
        })
    }

    /// Whether something did not fit in the lists.
    pub const fn overflowed(&self) -> bool {
        self.overflow
    }

    /// How many items are drawn.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether nothing is drawn.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The items needed to paint any row of `area`.
    pub(crate) fn pick(&self, area: Rect) -> Picked {
        let mut words = [0; _];
        for (i, item) in self.items.iter().enumerate() {
            if item.area.clip(area).is_empty() {
                continue;
            }
            // Nothing below a plain rectangle that covers the area shows.
            if item.opaque() && item.area.clip(area) == area {
                words = [0; _];
            }
            words[i / 32] |= 1 << (i % 32);
        }
        Picked(words)
    }

    /// Paints `area` into `out` row by row, one item at a time, bottom item
    /// first. Yields about every `slice` pixels of work, counting
    /// plain rectangles for less. A yield costs as much as a small item, so many
    /// of those share one.
    pub(crate) async fn paint(
        &self,
        area: Rect,
        out: &mut [Color],
        slice: i16,
        mut yield_now: impl AsyncFnMut(),
    ) {
        let picked = self.pick(area);
        let mut spent = 0;

        // Collect vertical spans where a later opaque item overwrites every
        // pixel across `area.x..area.right()`, so earlier items skip them.
        let mut spans = heapless::Vec::<(u8, u8, u8), 16>::new();
        let mut covered = RowMask::EMPTY;
        let mut last_opaque = 0usize;
        for idx in picked.iter() {
            let r = self.items[idx].opaque_rows(area);
            if r.start < r.end {
                let a = (r.start - area.y) as u8;
                let b = (r.end - area.y) as u8;
                covered.set_range(usize::from(a), usize::from(b));
                if spans.push((idx as u8, a, b)).is_ok() {
                    last_opaque = idx;
                }
            }
        }

        // Clear only rows not covered by any opaque item in this strip.
        let area_h = area.h as usize;
        let stride = area.w as usize;
        let mut clear_from = 0;
        while let Some(run) = covered.next_clear(clear_from, area_h) {
            clear_from = run.end;
            let dst = &mut out[run.start * stride..run.end * stride];
            for part in dst.chunks_mut(slice as usize * 8) {
                flat(part, Color(0));
                yield_now().await;
                spent = 0;
            }
        }

        for idx in picked.iter() {
            let item = &self.items[idx];
            let ink = item.area.clip(area);
            let row = item.row_cost(ink);
            let rel_start = (ink.y - area.y) as usize;
            let rel_end = (ink.bottom() - area.y) as usize;

            if idx < last_opaque {
                covered = RowMask::EMPTY;
                for &(sidx, a, b) in &spans {
                    if usize::from(sidx) > idx {
                        covered.set_range(usize::from(a), usize::from(b));
                    }
                }
            }
            let mut from = rel_start;
            while from < rel_end {
                let run = if idx < last_opaque {
                    let Some(r) = covered.next_clear(from, rel_end) else {
                        break;
                    };
                    r
                } else {
                    from..rel_end
                };
                from = run.end;
                let mut y = area.y + run.start as i16;
                let end = area.y + run.end as i16;
                while y < end {
                    let mut rows = (slice - spent) / row;
                    if rows < (end - y).min(4) {
                        yield_now().await;
                        spent = 0;
                        rows = (slice / row).max(1);
                    }
                    let band = Rect::new(ink.x, y, ink.w, rows.min(end - y));
                    item.band(&self.text, band, area, out);
                    spent += band.h * row + ITEM;
                    y += band.h;
                }
            }
        }
    }

    /// Paints pixels `x..` of row `y`, which lie inside the picked area.
    pub(crate) fn row(&self, picked: &Picked, x: i16, y: i16, out: &mut [Color]) {
        let right = x + out.len() as i16;
        let on = |a: Rect| y >= a.y && y < a.bottom();
        // Nothing below the last plain rectangle that spans the row shows.
        let mut first = None;
        for i in picked.iter() {
            let item = &self.items[i];
            if item.opaque() && on(item.area) && item.area.x <= x && item.area.right() >= right {
                first = Some(i);
            }
        }
        if first.is_none() {
            out.fill(Color(0));
        }
        for i in picked.iter().skip_while(|i| Some(*i) < first) {
            let item = &self.items[i];
            if on(item.area) {
                item.row(&self.text, y, x, out);
            }
        }
    }
}

/// What the panel will show once every dirty rectangle has been painted.
pub(crate) struct Shown {
    /// The area and digest of each item of the last scene, in `..len`.
    items: [(Rect, u32); MAX_ITEMS],
    len: usize,
    dirty: heapless::Vec<Rect, MAX_DIRTY>,
}

impl Shown {
    pub(crate) const fn new() -> Self {
        Self {
            items: [(Rect::new(0, 0, 0, 0), 0); MAX_ITEMS],
            len: 0,
            dirty: heapless::Vec::new(),
        }
    }

    /// Marks everything for repainting.
    pub(crate) fn invalidate(&mut self) {
        self.dirty.clear();
        let _ = self.dirty.push(Rect::FULL);
    }

    pub(crate) fn mark(&mut self, r: Rect) {
        let mut r = r.clip(Rect::FULL);
        if r.is_empty() {
            return;
        }
        // Join rectangles when painting both separately saves little.
        while let Some(i) = self.dirty.iter().position(|d| {
            let u = d.union(r).area();
            u <= d.area() + r.area() + 400
        }) {
            r = r.union(self.dirty.swap_remove(i));
        }
        if self.dirty.is_full() {
            let near = self
                .dirty
                .iter()
                .enumerate()
                .min_by_key(|(_, d)| d.union(r).area() - d.area());
            if let Some((i, _)) = near {
                r = r.union(self.dirty.swap_remove(i));
            }
        }
        let _ = self.dirty.push(r);
        // Overlapping rectangles can together exceed their bounding union even
        // when no individual pair met the merge rule above.
        if self.dirty.len() > 1 {
            let all = self.dirty.iter().copied().reduce(Rect::union).unwrap();
            let total: i32 = self.dirty.iter().map(|d| d.area()).sum();
            if all.area() <= total + (self.dirty.len() as i32 - 1) * 400 {
                self.dirty.clear();
                let _ = self.dirty.push(all);
            }
        }
    }

    /// Notes what differs from the last scene. Items are matched in order,
    /// so a change in stacking counts as a change.
    ///
    /// The new list is written over the old one, not beside it: the old one
    /// moves to the end, and the new one fills from the start what the
    /// comparison has passed.
    pub(crate) fn update(&mut self, scene: &Scene) {
        let len = core::mem::replace(&mut self.len, scene.items.len());
        self.items.copy_within(..len, MAX_ITEMS - len);
        // The old item to compare next, and how many new ones are written.
        let (mut from, mut kept) = (MAX_ITEMS - len, 0);
        for (n, item) in scene.items.iter().enumerate() {
            let id = (item.area, item.digest(&scene.text));
            match self.items[from..].iter().position(|o| *o == id) {
                Some(skip) => {
                    for gone in from..from + skip {
                        self.mark(self.items[gone].0);
                    }
                    from += skip + 1;
                }
                None => self.mark(id.0),
            }
            // Only over old items already passed. Both lists rarely come
            // close to full; if they do, the rest is worked out again below.
            if kept == n && n < from {
                self.items[n] = id;
                kept += 1;
            }
        }
        for gone in from..MAX_ITEMS {
            self.mark(self.items[gone].0);
        }
        for (slot, item) in self.items[kept..].iter_mut().zip(&scene.items[kept..]) {
            *slot = (item.area, item.digest(&scene.text));
        }
    }

    /// Takes up to `pixels` of the changed area, in columns from the left:
    /// the way the panel refreshes, so that a repaint can keep up with it.
    pub(crate) fn take(&mut self, pixels: usize) -> Option<Rect> {
        take(&mut self.dirty, pixels)
    }

    /// What [`Self::take`] will return, up to the last.
    pub(crate) fn pieces(&self, pixels: usize) -> impl Iterator<Item = Rect> + Clone + use<> {
        let mut dirty = self.dirty.clone();
        core::iter::from_fn(move || take(&mut dirty, pixels))
    }

    pub(crate) fn is_clean(&self) -> bool {
        self.dirty.is_empty()
    }
}

fn take(dirty: &mut heapless::Vec<Rect, MAX_DIRTY>, pixels: usize) -> Option<Rect> {
    let (i, d) = dirty.iter_mut().enumerate().min_by_key(|(_, d)| d.x)?;
    let columns = ((pixels / d.h as usize) as i16).clamp(1, COLUMNS);
    let part = Rect::new(d.x, d.y, d.w.min(columns), d.h);
    d.x += part.w;
    d.w -= part.w;
    if d.is_empty() {
        dirty.swap_remove(i);
    }
    Some(part)
}

#[cfg(test)]
mod tests {
    use super::*;

    static PIXEL: Font = Font {
        chars: b" .AW",
        glyphs: &[
            Glyph {
                offset: 0,
                w: 0,
                h: 0,
                x: 0,
                top: 0,
                advance: 32,
            },
            Glyph {
                offset: 0,
                w: 1,
                h: 1,
                x: 0,
                top: 1,
                advance: 32,
            },
            Glyph {
                offset: 0,
                w: 1,
                h: 2,
                x: 0,
                top: 2,
                advance: 32,
            },
            Glyph {
                offset: 0,
                w: 2,
                h: 2,
                x: 0,
                top: 2,
                advance: 48,
            },
        ],
        bits: &[0xc0, 0xc0],
        mono: true,
        cap: 2,
    };

    #[test]
    fn items_stay_small() {
        // Text lives in the scene's arena, so an item is no bigger than the
        // largest of its other kinds: 32 bytes with 32-bit pointers.
        let words = 4 * size_of::<usize>();
        assert!(size_of::<Item>() <= 16 + words, "{}", size_of::<Item>());
        if size_of::<usize>() == 4 {
            assert_eq!(size_of::<Item>(), 32);
        }
    }

    #[test]
    fn every_text_keeps_its_own_part_of_the_arena() {
        let mut s = Scene::new();
        let words = ["A", "AW.A", "", "W W", "AAAAAAAAAAAAAAAAAAAA"];
        for (i, t) in words.iter().enumerate() {
            s.text(&PIXEL, (0, 10 + i as i16 * 4), Align::Left, Color(1), t);
        }
        let texts: Vec<_> = s.texts().map(|(_, t)| t).collect();
        // Text without ink draws nothing and takes no room.
        assert_eq!(texts, ["A", "AW.A", "W W", "AAAAAAAAAAAAAAAAAAAA"]);
        assert_eq!(s.text.len(), 28);
        assert!(!s.overflowed());
        s.clear();
        assert!(s.text.is_empty() && s.texts().next().is_none());
    }

    #[test]
    fn a_full_arena_is_an_overflow_not_a_cut() {
        let mut s = Scene::new();
        let text = "AAAAAAAAAAAAAAAAAAAA";
        for _ in 0..TEXT_ARENA / text.len() {
            s.text(&PIXEL, (0, 10), Align::Left, Color(1), text);
        }
        let left = TEXT_ARENA % text.len();
        assert!(!s.overflowed());
        s.text(&PIXEL, (0, 10), Align::Left, Color(1), &text[..left + 1]);
        assert!(s.overflowed());
        assert!(s.texts().all(|(_, t)| t == text));
        s.text(&PIXEL, (0, 10), Align::Left, Color(1), &text[..left]);
        assert_eq!(s.text.len(), TEXT_ARENA);
    }

    #[test]
    fn zero_scale_draws_nothing() {
        static SPRITE: Sprite = Sprite {
            rows: &["ab", "ba"],
        };
        let mut s = Scene::new();
        assert_eq!(
            s.text_with(&PIXEL, (5, 5), Align::Left, Color(1), "AW", 0, 0),
            0
        );
        s.sprite(&SPRITE, &[(b'a', Color(3))], (0, 0), 0, false);
        assert!(s.is_empty() && !s.overflowed());
        let mut out = [Color(7); WIDTH as usize];
        let picked = s.pick(Rect::FULL);
        s.row(&picked, 0, 0, &mut out);
        assert!(out.iter().all(|c| *c == Color(0)));
    }

    #[test]
    fn long_text_is_cut_between_characters() {
        let mut s = Scene::new();
        // 19 bytes of ASCII, then a two-byte character across the limit.
        let text = "AAAAAAAAAAAAAAAAAAAé";
        assert_eq!(text.len(), MAX_TEXT + 1);
        s.text(&PIXEL, (0, 10), Align::Left, Color(1), text);
        assert!(s.overflowed());
        assert_eq!(
            s.texts().next().map(|(_, t)| t),
            Some(&text[..MAX_TEXT - 1])
        );

        // Characters the font lacks keep their bytes and draw nothing.
        let mut s = Scene::new();
        s.text(&PIXEL, (0, 10), Align::Left, Color(1), "AéW");
        assert!(!s.overflowed());
        assert_eq!(s.texts().next().map(|(_, t)| t), Some("AéW"));

        // A limit that falls exactly between characters keeps all of them.
        let mut s = Scene::new();
        s.text(
            &PIXEL,
            (0, 10),
            Align::Left,
            Color(1),
            "AAAAAAAAAAAAAAAAAAé",
        );
        assert!(!s.overflowed());
    }

    fn paint_now(s: &Scene, area: Rect) -> Vec<Color> {
        use core::{
            future::Future,
            pin::pin,
            task::{Context, Poll, Waker},
        };
        let mut out = vec![Color(0x5555); area.area() as usize];
        {
            let job = pin!(s.paint(area, &mut out, 450, async || {}));
            let Poll::Ready(()) = job.poll(&mut Context::from_waker(Waker::noop())) else {
                unreachable!()
            };
        }
        out
    }

    #[test]
    fn a_covering_fill_hides_what_is_below_it() {
        let area = Rect::new(10, 10, 20, 20);
        let mut s = Scene::new();
        s.fill(Rect::new(0, 0, 40, 40), Color(1));
        s.text(&PIXEL, (12, 20), Align::Left, Color(2), "W");
        // Covers the area, so only it and what is above it are painted.
        s.fill(Rect::new(5, 5, 30, 30), Color(3));
        s.round(
            Rect::new(10, 10, 8, 8),
            Round {
                fill: Some(Color(4)),
                radius: [4; 4],
                ..Round::default()
            },
        );
        // Opaque, but does not cover the area: no help.
        s.fill(Rect::new(20, 10, 10, 20), Color(5));
        assert_eq!(s.pick(area).iter().collect::<Vec<_>>(), [2, 3, 4]);
        let out = paint_now(&s, area);
        // Rounded corners let the fill below them show, never black.
        assert_eq!(out[0], Color(3));
        assert!(out.iter().all(|c| [3, 4, 5].contains(&c.0) || c.0 > 5));
        assert_eq!(out[19], Color(5));

        // Rounded, masked or partial items are never taken as covering.
        let mut s = Scene::new();
        s.fill(Rect::new(0, 0, 40, 40), Color(1));
        s.round(
            Rect::new(0, 0, 40, 40),
            Round {
                fill: Some(Color(4)),
                radius: [6; 4],
                ..Round::default()
            },
        );
        assert_eq!(s.pick(Rect::new(0, 0, 40, 40)).iter().count(), 2);
        assert_eq!(paint_now(&s, Rect::new(0, 0, 40, 40))[0], Color(1));
        // Nothing opaque: painted over black.
        let mut s = Scene::new();
        s.text(&PIXEL, (12, 20), Align::Left, Color(2), "A");
        assert!(paint_now(&s, area).iter().all(|c| [0, 2].contains(&c.0)));
    }

    /// The comparison as first written, with the old list on the side.
    fn plain_update(old: &[(Rect, u32)], scene: &Scene) -> Vec<Rect> {
        let mut shown = Shown::new();
        let mut from = 0;
        for item in &scene.items {
            let id = (item.area, item.digest(&scene.text));
            match old[from..].iter().position(|o| *o == id) {
                Some(skip) => {
                    for gone in &old[from..from + skip] {
                        shown.mark(gone.0);
                    }
                    from += skip + 1;
                }
                None => shown.mark(id.0),
            }
        }
        for gone in &old[from..] {
            shown.mark(gone.0);
        }
        shown.dirty.to_vec()
    }

    #[test]
    fn changes_are_found_in_place_as_they_were_beside() {
        let mut seed = 11u32;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) % n
        };
        let mut shown = Shown::new();
        let mut scene = Scene::new();
        let mut last: Vec<(Rect, u32)> = Vec::new();
        for round in 0..3_000 {
            // From empty to full, and mostly small changes to the last one.
            let n = match round % 7 {
                0 => next(MAX_ITEMS as u32 + 1),
                _ => scene.len() as u32,
            };
            let mut next_scene = Scene::new();
            for i in 0..n as usize {
                let keep = i < scene.len() && next(6) != 0;
                let r = if keep {
                    scene.items[i].full
                } else {
                    Rect::new(
                        next(270) as i16,
                        next(230) as i16,
                        1 + next(9) as i16,
                        1 + next(9) as i16,
                    )
                };
                if keep && next(4) == 0 {
                    next_scene.text(&PIXEL, (r.x, r.y + 2), Align::Left, Color(1), "AW");
                } else {
                    let c = if keep { 1 } else { next(3) as u16 };
                    next_scene.fill(r, Color(c));
                }
            }
            scene = next_scene;
            shown.dirty.clear();
            let want = plain_update(&last, &scene);
            shown.update(&scene);
            assert_eq!(shown.dirty.to_vec(), want, "round {round}");
            last = (scene.items.iter())
                .map(|i| (i.area, i.digest(&scene.text)))
                .collect();
            assert_eq!(shown.items[..shown.len], last[..], "round {round}");
        }
    }

    #[test]
    fn fitted_pixel_text_leaves_room_for_both_dots_at_the_drawn_scale() {
        const DOT: Glyph = Glyph {
            offset: 0,
            w: 1,
            h: 1,
            x: 0,
            top: 1,
            advance: 32,
        };
        static FONT: Font = Font {
            chars: b".A",
            glyphs: &[DOT, DOT],
            bits: &[0x80],
            mono: true,
            cap: 1,
        };
        let mut scene = Scene::new();
        // At 3x, four advances of 6 px with three 2 px gaps just fit.
        let width =
            scene.text_fit_with(&[&FONT], 30, (0, 3), Align::Left, Color(1), "AAAAAA", 2, 3);
        assert_eq!(width, 30);
        assert_eq!(scene.texts().next(), Some((Rect::new(0, 0, 27, 3), "AA..")));
    }

    #[test]
    fn text_fit_skips_fonts_that_lack_a_character() {
        const fn g(advance: u16) -> Glyph {
            Glyph {
                offset: 0,
                w: 1,
                h: 1,
                x: 0,
                top: 1,
                advance,
            }
        }
        static NARROW_LETTERS: Font = Font {
            chars: b"ab",
            glyphs: &[g(16), g(16)],
            bits: &[0xf0],
            mono: false,
            cap: 1,
        };
        static WIDE_ALL: Font = Font {
            chars: b"!.ab",
            glyphs: &[g(64), g(64), g(64), g(64)],
            bits: &[0xf0],
            mono: false,
            cap: 1,
        };
        let mut s = Scene::new();
        let fonts = [&NARROW_LETTERS, &WIDE_ALL];
        let width = s.text_fit(&fonts, 100, (0, 10), Align::Left, Color(0), "ab!");
        assert_eq!(width, 12, "drawn in the font that has `!`");
        let width = s.text_fit(&fonts, 100, (0, 10), Align::Left, Color(0), "ab");
        assert_eq!(width, 2);
    }

    // The outline one pixel at a time, without any shortcuts.
    /// Left and right edge of a rounded rectangle on row `y`, in 1/16 pixels.
    fn plain_edges(f: Rect, radius: [i16; 4], y: i16) -> Option<(i32, i32)> {
        if y < f.y || y >= f.bottom() || f.w <= 0 {
            return None;
        }
        let inset = |top: i16, bottom: i16| {
            let (r, d) = if y - f.y < top {
                (top, y - f.y)
            } else if f.bottom() - 1 - y < bottom {
                (bottom, f.bottom() - 1 - y)
            } else {
                return 0;
            };
            // Distance from the circle's centre to the middle of the row.
            let (r16, d16) = (i32::from(r) * 16, i32::from(r - d) * 16 - 8);
            r16 - ((r16 * r16 - d16 * d16).max(0) as u32).isqrt() as i32
        };
        Some((
            i32::from(f.x) * 16 + inset(radius[0], radius[3]),
            i32::from(f.right()) * 16 - inset(radius[1], radius[2]),
        ))
    }

    fn plain_row(f: Rect, r: &Round, y: i16, from: i16, out: &mut [Color]) {
        let cap = f.w.min(f.h) / 2;
        let radius = r.radius.map(|v| i16::from(v).min(cap));
        let outer = plain_edges(f, radius, y);
        let w = r.line.map_or(0, |l| i16::from(l.0));
        let inner = Rect::new(f.x + w, f.y + w, f.w - 2 * w, f.h - 2 * w);
        let inside = plain_edges(inner, radius.map(|v| (v - w).max(0)), y);
        let level = y < f.y + w || y >= f.bottom() - w;
        for (x, px) in (from..).zip(out) {
            let (o, n) = (cover(i32::from(x), outer), cover(i32::from(x), inside));
            if let Some(c) = r.fill {
                *px = px.mix(c, o);
            }
            let along = if level { x - f.x } else { y - f.y };
            if let Some((_, c)) = r.line
                && o > n
                && (!r.dashed || along.rem_euclid(13) < 8)
            {
                *px = px.mix(c, o - n);
            }
        }
    }

    #[test]
    fn rounded_corners_and_outlines_match_a_plain_painter() {
        let mut seed = 7u32;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((seed >> 8) % n) as i16
        };
        for _ in 0..20_000 {
            let f = Rect::new(next(30) - 5, 0, 1 + next(60), 1 + next(40));
            let style = Round {
                fill: (next(3) != 0).then_some(Color(0x1234)),
                line: (next(3) != 0).then(|| (next(6) as u8, Color(0xfedc))),
                radius: core::array::from_fn(|_| next(34) as u8),
                dashed: next(4) == 0,
            };
            // `Item::row` only asks for pixels inside the rectangle.
            let from = f.x + next(f.w as u32);
            let len = 1 + next((f.right() - from) as u32) as usize;
            for y in 0..f.h {
                let mut fast = [Color(0x8410); 64];
                let mut plain = fast;
                round_row(f, &style, y, from, &mut fast[..len]);
                plain_row(f, &style, y, from, &mut plain[..len]);
                assert_eq!(fast, plain, "row {y} of {f:?} from {from}, {style:?}");
            }
        }
    }

    #[test]
    fn rounded_bands_match_a_plain_painter() {
        let mut seed = 19u32;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((seed >> 8) % n) as i16
        };
        for _ in 0..10_000 {
            let f = Rect::new(next(30) - 5, next(20) - 5, 1 + next(60), 1 + next(40));
            let style = Round {
                fill: (next(3) != 0).then_some(Color(0x1234)),
                line: (next(3) != 0).then(|| (next(6) as u8, Color(0xfedc))),
                radius: core::array::from_fn(|_| next(34) as u8),
                dashed: next(4) == 0,
            };
            let bx = f.x + next(f.w as u32);
            let bw = 1 + next((f.right() - bx) as u32);
            let by = f.y + next(f.h as u32);
            let bh = 1 + next((f.bottom() - by) as u32);
            let band = Rect::new(bx, by, bw, bh);
            let pad_l = next(5);
            let pad_t = next(5);
            let area = Rect::new(
                bx - pad_l,
                by - pad_t,
                pad_l + bw + next(8),
                pad_t + bh + next(8),
            );
            let mut fast = vec![Color(0x8410); area.area() as usize];
            let mut plain = fast.clone();
            round_band(f, &style, band, area, &mut fast);
            let stride = area.w as usize;
            let lead = (band.x - area.x) as usize;
            for y in band.y..band.bottom() {
                let at = (y - area.y) as usize * stride + lead;
                plain_row(f, &style, y, band.x, &mut plain[at..at + band.w as usize]);
            }
            assert_eq!(fast, plain, "band {band:?} of {f:?} in {area:?}, {style:?}");
        }
    }

    #[test]
    fn partial_vertical_occlusion_matches_row_by_row() {
        let area = Rect::new(16, 0, 16, 240);
        let mut s = Scene::new();
        // Background text and shapes spanning the strip, partially covered by
        // opaque fills and rounded rectangles with flat middle bands.
        s.fill(Rect::new(0, 0, 64, 240), Color(0x1111));
        s.text(&PIXEL, (18, 40), Align::Left, Color(0x2222), "AW");
        s.round(
            Rect::new(10, 20, 40, 80),
            Round {
                fill: Some(Color(0x3333)),
                line: Some((3, Color(0x4444))),
                radius: [12, 12, 16, 16],
                dashed: false,
            },
        );
        // Opaque middle of a second rounded rect covering rows 120..190.
        s.round(
            Rect::new(0, 110, 80, 90),
            Round {
                fill: Some(Color(0x5555)),
                line: Some((2, Color(0x6666))),
                radius: [10; 4],
                dashed: false,
            },
        );
        // Plain fill covering the bottom rows.
        s.fill(Rect::new(16, 200, 16, 40), Color(0x7777));

        let fast = paint_now(&s, area);
        let picked = s.pick(area);
        let mut ref_out = vec![Color(0x5555); area.area() as usize];
        for (row_idx, dst) in ref_out.chunks_exact_mut(area.w as usize).enumerate() {
            s.row(&picked, area.x, area.y + row_idx as i16, dst);
        }
        assert_eq!(fast, ref_out);
    }

    #[test]
    fn overlapping_dirty_rects_collapse_to_their_union() {
        let mut shown = Shown::new();
        // Two wide rects and two tall rects whose pairwise unions exceed the
        // per-pair slack, yet whose combined area exceeds the screen union.
        shown.mark(Rect::new(0, 0, 280, 60));
        shown.mark(Rect::new(0, 180, 280, 60));
        shown.mark(Rect::new(0, 0, 150, 240));
        shown.mark(Rect::new(130, 0, 150, 240));
        assert_eq!(shown.dirty.as_slice(), &[Rect::FULL]);

        // Distant non-overlapping rects stay separate.
        let mut shown = Shown::new();
        shown.mark(Rect::new(0, 0, 20, 20));
        shown.mark(Rect::new(260, 220, 20, 20));
        assert_eq!(shown.dirty.len(), 2);
    }
}
