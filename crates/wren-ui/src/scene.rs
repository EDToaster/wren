//! A [`Scene`] is the whole picture as a flat list, back to front. It is
//! rebuilt from scratch every time and compared with the previous one, so a
//! screen never tracks what changed.

use core::ops::Range;

use crate::{
    Color, Command, Font, HEIGHT, Mask, Sprite, WIDTH,
    art::{Glyph, Palette, tint},
    color::flat,
};

/// Most items one scene can hold.
pub const MAX_ITEMS: usize = 128;
/// Most touch targets one scene can hold.
pub const MAX_TARGETS: usize = 16;
const MAX_DIRTY: usize = 12;
/// Longest text one item can hold, in bytes.
pub const MAX_TEXT: usize = 20;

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
    fn union(self, o: Self) -> Self {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        Self::new(
            x,
            y,
            self.right().max(o.right()) - x,
            self.bottom().max(o.bottom()) - y,
        )
    }
    fn area(self) -> i32 {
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
        text: heapless::String<MAX_TEXT>,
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
    fn digest(&self) -> u32 {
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
                text,
                spacing,
                scale,
                pen,
                base,
            } => {
                d.num(3);
                d.num(addr(core::ptr::from_ref(*font).addr()));
                d.num(u32::from(color.0));
                d.add(text.as_bytes());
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

    /// Whether rows `y - 1` and `y` of this item are certain to look alike.
    fn repeats(&self, y: i16) -> bool {
        let on = |y: i16| y >= self.area.y && y < self.area.bottom();
        if !on(y) || !on(y - 1) {
            return on(y) == on(y - 1);
        }
        let f = self.full;
        let same_cell = |from: i16, scale: u8| {
            let s = i16::from(scale);
            (y - from).rem_euclid(s) != 0
        };
        match &self.kind {
            Kind::Fill(_) => true,
            Kind::Round(r) => {
                // Between the corners and the level parts of the outline.
                let [a, b, c, d] = r.radius;
                let w = r.line.map_or(0, |l| l.0);
                let (top, bottom) = (a.max(b).max(w), c.max(d).max(w));
                !r.dashed && y > f.y + i16::from(top) && y < f.bottom() - i16::from(bottom)
            }
            Kind::Sprite { scale, .. } => same_cell(f.y, *scale),
            Kind::Text { scale, base, .. } => same_cell(*base, *scale),
            Kind::Mask { .. } => false,
        }
    }

    /// Lays this item over `out`, the pixels `x0..` of row `y`.
    fn row(&self, y: i16, x0: i16, out: &mut [Color]) {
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
                text,
                spacing,
                scale,
                pen,
                base,
            } => {
                let s = i32::from(*scale);
                let mut at = i32::from(*pen) * 16;
                for c in text.bytes() {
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
fn edges(f: Rect, radius: [i16; 4], y: i16) -> Option<(i32, i32)> {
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

/// How much of pixel `x` lies between two 1/16 edges, of 32.
#[inline(always)]
fn cover(x: i32, e: Option<(i32, i32)>) -> u32 {
    e.map_or(0, |(l, r)| {
        ((r.min(x * 16 + 16) - l.max(x * 16)).clamp(0, 16) * 2) as u32
    })
}

/// The part of `out`, which starts at pixel `from`, that lies wholly
/// between two edges. Everything in it has the same coverage.
fn solid(e: Option<(i32, i32)>, from: i16, len: usize) -> Range<usize> {
    let Some((l, r)) = e else { return 0..0 };
    let at = |x: i32| (x - i32::from(from)).clamp(0, len as i32) as usize;
    let (a, b) = (at((l + 15) >> 4), at(r >> 4));
    a..b.max(a)
}

fn round_row(f: Rect, r: &Round, y: i16, from: i16, out: &mut [Color]) {
    let cap = f.w.min(f.h) / 2;
    let radius = r.radius.map(|v| i16::from(v).min(cap));
    let outer = edges(f, radius, y);
    if let Some(c) = r.fill {
        let full = solid(outer, from, out.len());
        flat(&mut out[full.clone()], c);
        for i in (0..full.start).chain(full.end..out.len()) {
            out[i] = out[i].mix(c, cover(i32::from(from) + i as i32, outer));
        }
    }
    let Some((w, line)) = r.line else { return };
    let w = i16::from(w);
    let inner = Rect::new(f.x + w, f.y + w, f.w - 2 * w, f.h - 2 * w);
    let inside = edges(inner, radius.map(|v| (v - w).max(0)), y);
    let level = y < f.y + w || y >= f.bottom() - w;
    let dash = |v: i16| v.rem_euclid(13) < 8;
    // No outline inside the inner edge.
    let hole = solid(inside, from, out.len());
    for i in (0..hole.start).chain(hole.end..out.len()) {
        let x = from + i as i16;
        let (o, n) = (cover(i32::from(x), outer), cover(i32::from(x), inside));
        if o > n && (!r.dashed || dash(if level { x - f.x } else { y - f.y })) {
            out[i] = out[i].mix(line, o - n);
        }
    }
}

/// The items that touch one rectangle, so painting it row by row does not
/// look at the whole scene each time.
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

/// The picture being described. Later items cover earlier ones.
pub struct Scene {
    items: heapless::Vec<Item, MAX_ITEMS>,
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
            targets: heapless::Vec::new(),
            clip: Rect::FULL,
            overflow: false,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.items.clear();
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
        let width = font.width(text, spacing, scale);
        let pen = match align {
            Align::Left => x,
            Align::Center => x - width / 2,
            Align::Right => x - width,
        };
        let mut kept = heapless::String::new();
        let s = i32::from(scale);
        let (mut at, mut ink) = (i32::from(pen) * 16, None::<Rect>);
        for c in text.bytes() {
            if kept.push(char::from(c)).is_err() {
                self.overflow = true;
                break;
            }
            let Some(g) = font.glyph(c) else { continue };
            let left = ((at + 8) >> 4) as i16 + i16::from(g.x) * s as i16;
            at += i32::from(g.advance) * s + i32::from(spacing) * 16;
            if g.w != 0 {
                let r = Rect::new(
                    left,
                    y - i16::from(g.top) * s as i16,
                    i16::from(g.w) * s as i16,
                    i16::from(g.h) * s as i16,
                );
                ink = Some(ink.map_or(r, |i| i.union(r)));
            }
        }
        if let Some(ink) = ink {
            self.push(
                ink,
                ink,
                Kind::Text {
                    font,
                    color,
                    text: kept,
                    spacing,
                    scale,
                    pen,
                    base: y,
                },
            );
        }
        width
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
        if let Some(font) = fonts
            .iter()
            .find(|f| f.has(text) && f.width(text, spacing, scale) <= max)
        {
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
            Kind::Text { text, .. } => Some((i.full, text.as_str())),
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

    /// Whether row `y` of the picked area is certain to look like the row
    /// above, which must be in the area too.
    pub(crate) fn repeats(&self, picked: &Picked, y: i16) -> bool {
        picked.iter().all(|i| self.items[i].repeats(y))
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
                item.row(y, x, out);
            }
        }
    }
}

/// What the panel will show once every dirty rectangle has been painted.
pub(crate) struct Shown {
    items: heapless::Vec<(Rect, u32), MAX_ITEMS>,
    dirty: heapless::Vec<Rect, MAX_DIRTY>,
}

impl Shown {
    pub(crate) const fn new() -> Self {
        Self {
            items: heapless::Vec::new(),
            dirty: heapless::Vec::new(),
        }
    }

    /// Marks everything for repainting.
    pub(crate) fn invalidate(&mut self) {
        self.dirty.clear();
        let _ = self.dirty.push(Rect::FULL);
    }

    fn mark(&mut self, r: Rect) {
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
    }

    /// Notes what differs from the last scene. Items are matched in order,
    /// so a change in stacking counts as a change.
    pub(crate) fn update(&mut self, scene: &Scene) {
        let old = core::mem::take(&mut self.items);
        let mut from = 0;
        for item in &scene.items {
            let id = (item.area, item.digest());
            match old[from..].iter().position(|o| *o == id) {
                Some(skip) => {
                    for gone in &old[from..from + skip] {
                        self.mark(gone.0);
                    }
                    from += skip + 1;
                }
                None => self.mark(id.0),
            }
            let _ = self.items.push(id);
        }
        for gone in &old[from..] {
            self.mark(gone.0);
        }
    }

    /// Takes up to `pixels` of the changed area.
    pub(crate) fn take(&mut self, pixels: usize) -> Option<Rect> {
        let d = self.dirty.first_mut()?;
        let rows = ((pixels / d.w as usize) as i16).max(1);
        let part = Rect::new(d.x, d.y, d.w, d.h.min(rows));
        d.y += part.h;
        d.h -= part.h;
        if d.is_empty() {
            self.dirty.remove(0);
        }
        Some(part)
    }

    pub(crate) fn is_clean(&self) -> bool {
        self.dirty.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
