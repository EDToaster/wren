//! The main view: layer bays above a branch with the wren on it, and the
//! computer strip below. Warnings and battery levels take a band over the
//! foot of the bays, never the strip, so the computer always shows.

use core::{fmt::Write, ops::Range};

use super::{
    AMBER, AMBER_INK, AMBER_ON, AMBER_SUB, BARK, BG, CREAM, DIM, INK, MOSS, MOSS_ON, art, parts,
    wren,
};
use crate::{
    Alert, AlertKind, Align, Battery, Color, Cx, Dir, HEIGHT, Half, HostLink, LAYERS, Mask, Model,
    Rect, Round, Scene, Side, Target, WIDTH,
};

/// Bottom of the bays, top of the computer strip.
const BAYS_BOTTOM: i16 = 184;
/// Width of a bay that is not active; the active one takes the rest.
const NARROW: i16 = 60;
/// Most bays shown at once. A fifth would be too narrow to touch.
const MAX_BAYS: u8 = 4;
const NUM_BIG_BASE: i16 = 72;
const NAME_BIG_BASE: i16 = 105;
const NUM_BASE: i16 = 69;
const NAME_BASE: i16 = 99;
/// Room left at each side of a bay's name.
const NAME_PAD: i16 = 4;
/// The lock sits this far right of the active layer's number.
const LOCK_GAP: i16 = 5;
const LOCK_Y: i16 = 30;
/// Lines between two narrow bays.
const SEPARATOR: Color = Color::hex(0x26322a);
const SEPARATOR_Y: Range<i16> = 22..162;
/// Dots at the edge when more layers lie beyond the bays shown.
const MORE_Y: i16 = 118;
/// Top of the branch mask.
const BRANCH_Y: i16 = 152;
/// Where the twigs grow from and the wren's feet rest.
const PERCH: i16 = 162;
const HOP_MS: u64 = 190;
const HOP_HEIGHT: i32 = 13;
/// How far the wren dips per key, as if pecking.
const PECK: i16 = 2;
/// How high it bobs while a computer connects.
const FLUTTER: i16 = 5;

/// Held modifiers: chips centred along the top.
const MODS_Y: i16 = 3;
const CHIP: (i16, i16) = (26, 24);
const CHIP_GAP: i16 = 4;

const STRIP: Rect = Rect::new(0, BAYS_BOTTOM, WIDTH, HEIGHT - BAYS_BOTTOM);
const HOST_X: i16 = 32;
const HOST_BASE: i16 = 224;
const ROUTE_BASE: i16 = 222;
/// Names, routes and states end here, before the batteries.
const HOST_END: i16 = 222;
const GAP: i16 = 8;
const BATTERIES_X: [i16; 2] = [228, 246];
const BATTERIES_Y: i16 = 199;
/// A sideways swipe slides the current computer this far to show the next.
const SLIDE: i16 = 200;

/// Warnings and battery levels.
const BAND: Rect = Rect::new(0, 112, WIDTH, 72);
const ALERT_BASE: i16 = BAND.y + 36;
const ALERT_SUB_BASE: i16 = BAND.y + 61;
const PEEK_BASE: i16 = BAND.y + 48;
const PEEK_CENTERS: [i16; 2] = [WIDTH / 4, WIDTH * 3 / 4];

/// The lit bay: calm moss for the base, then leaf, sloe, dusk, lichen,
/// heather, hawthorn and elder.
const LIT: [Color; LAYERS] = [
    Color::hex(0x3d5c42),
    Color::hex(0x8cc09a),
    Color::hex(0xd9a3b3),
    Color::hex(0xa9badb),
    Color::hex(0xc4d38a),
    Color::hex(0xc3a9d9),
    Color::hex(0xe7b7a1),
    Color::hex(0x9fd0cf),
];

pub fn draw(cx: &Cx<'_>, s: &mut Scene) {
    let bays = Bays::new(cx.model, cx.model.layer);
    s.background(BG);
    for layer in bays.layers() {
        if layer == bays.active {
            active_bay(cx, s, &bays);
        } else {
            narrow_bay(cx, s, bays.rect(layer), layer);
        }
    }
    separators_and_edges(s, &bays);
    branch(s, &bays);
    bird(cx, s, &bays);
    mods(cx, s);
    strip(cx, s);
    match (cx.alert, cx.peek) {
        (Some(alert), _) => alert_band(cx, s, alert),
        (None, true) => peek_band(cx, s),
        (None, false) => {}
    }

    let band = cx.alert.is_some() || cx.peek;
    for layer in bays.layers() {
        let r = bays.rect(layer);
        let h = if band { BAND.y } else { r.h };
        s.touch(Rect { h, ..r }, Target::Lock(layer));
    }
    s.touch(STRIP, Target::Hosts);
    if cx.alert.is_some() {
        s.touch(BAND, Target::Alert);
    }
}

/// Which layers have a bay, and where they are.
struct Bays {
    first: u8,
    shown: u8,
    count: u8,
    active: u8,
}

impl Bays {
    /// Up to four bays in a row that include `active`. One layer below it
    /// stays in view where possible, so touch can step down as well as up.
    /// `active` may be above the layers with keys: it is still the layer in use.
    fn new(model: &Model, active: u8) -> Self {
        let active = active.min(LAYERS as u8 - 1);
        let count = model.layer_count.max(active + 1).clamp(1, LAYERS as u8);
        let shown = count.min(MAX_BAYS);
        Self {
            first: active.saturating_sub(1).min(count - shown),
            shown,
            count,
            active,
        }
    }
    fn layers(&self) -> Range<u8> {
        self.first..self.first + self.shown
    }
    fn wide(&self) -> i16 {
        WIDTH - NARROW * i16::from(self.shown - 1)
    }
    fn rect(&self, layer: u8) -> Rect {
        let i = i16::from(layer - self.first);
        let past_active = if layer > self.active {
            self.wide() - NARROW
        } else {
            0
        };
        let w = if layer == self.active {
            self.wide()
        } else {
            NARROW
        };
        Rect::new(i * NARROW + past_active, 0, w, BAYS_BOTTOM)
    }
    fn center(&self, layer: u8) -> i16 {
        let r = self.rect(layer);
        r.x + r.w / 2
    }
}

fn active_bay(cx: &Cx<'_>, s: &mut Scene, bays: &Bays) {
    let layer = bays.active;
    let r = bays.rect(layer);
    let lit = LIT[usize::from(layer)];
    let pressed = cx.pressed == Some(Target::Lock(layer));
    s.fill(r, if pressed { lit.mix(CREAM, 6) } else { lit });
    let ink = if layer == 0 { CREAM } else { INK };
    let mid = r.x + r.w / 2;
    let w = s.text(
        &art::NUM_BIG,
        (mid, NUM_BIG_BASE),
        Align::Center,
        ink,
        digit(layer),
    );
    if cx.is_locked() {
        s.mask(&art::LOCK, (mid + w / 2 + LOCK_GAP, LOCK_Y), ink, false);
    }
    s.text_fit(
        &[&art::SERIF, &art::SERIF_SMALL],
        r.w - 2 * NAME_PAD,
        (mid, NAME_BIG_BASE),
        Align::Center,
        ink,
        &cx.model.layer_name(layer),
    );
}

fn narrow_bay(cx: &Cx<'_>, s: &mut Scene, r: Rect, layer: u8) {
    if cx.pressed == Some(Target::Lock(layer)) {
        s.fill(r, MOSS_ON);
    }
    let mid = r.x + r.w / 2;
    s.text(&art::NUM, (mid, NUM_BASE), Align::Center, DIM, digit(layer));
    s.text_fit(
        &[&art::SERIF_SMALL],
        r.w - 2 * NAME_PAD,
        (mid, NAME_BASE),
        Align::Center,
        DIM,
        &cx.model.layer_name(layer),
    );
}

/// A layer's number. Layers stop at 7.
fn digit(layer: u8) -> &'static str {
    let i = usize::from(layer.min(LAYERS as u8 - 1));
    &"01234567"[i..=i]
}

fn separators_and_edges(s: &mut Scene, bays: &Bays) {
    for layer in bays.layers().skip(1) {
        if layer != bays.active && layer - 1 != bays.active {
            let x = bays.rect(layer).x - 1;
            let y = SEPARATOR_Y;
            s.fill(Rect::new(x, y.start, 2, y.end - y.start), SEPARATOR);
        }
    }
    let more = |s: &mut Scene, x: i16| {
        for i in 0..3 {
            s.fill(Rect::new(x, MORE_Y + i * 8, 3, 3), DIM);
        }
    };
    if bays.first > 0 {
        more(s, 3);
    }
    if bays.first + bays.shown < bays.count {
        more(s, WIDTH - 6);
    }
}

fn branch(s: &mut Scene, bays: &Bays) {
    s.mask(&art::BRANCH, (0, BRANCH_Y), BARK, false);
    for layer in bays.layers().filter(|l| *l != bays.active) {
        s.mask(
            &art::TWIG,
            (bays.center(layer) - 3, PERCH - 15),
            BARK,
            false,
        );
    }
}

/// The wren perches over the active bay, hops there when the layer
/// changes, turns toward a bay under the finger or the way of a swipe,
/// bobs while a computer connects and dips while keys are down.
fn bird(cx: &Cx<'_>, s: &mut Scene, bays: &Bays) {
    let home = bays.center(bays.active) - wren::W / 2;
    let (mut x, mut y) = (home, PERCH - wren::FEET);
    let mut flip = false;
    if let Some(t) = cx.tween(cx.layer_age, HOP_MS) {
        let from = Bays::new(cx.model, cx.last_layer);
        let from = from.center(from.active) - wren::W / 2;
        x = from + (i32::from(home - from) * t / 255) as i16;
        y -= (HOP_HEIGHT * 4 * t * (255 - t) / (255 * 255)) as i16;
        flip = home < from;
    }
    if let Some(Target::Lock(n)) = cx.pressed
        && bays.layers().contains(&n)
    {
        flip = n < bays.active;
    }
    if let Some(d) = cx.drag {
        flip = match d.dir {
            Dir::Left => true,
            Dir::Right => false,
            _ => flip,
        };
    }
    // It flutters when a connection starts, then waits quietly.
    if cx.model.link() == HostLink::Connecting && cx.fresh(cx.link_age) && cx.blink(160) {
        y -= FLUTTER;
    }
    if cx.keys != 0 {
        y += PECK;
        x += if flip { -PECK } else { PECK };
    }
    let body = if bays.active == 0 {
        wren::LIGHT
    } else {
        wren::DARK
    };
    wren::draw(s, (x, y), body, flip);
}

fn mods(cx: &Cx<'_>, s: &mut Scene) {
    let m = cx.model.mods;
    let held: [(bool, &'static Mask); 4] = [
        (m.ctrl, &art::CTRL),
        (m.shift, &art::SHIFT),
        (m.alt, &art::ALT),
        (m.gui, &art::GUI),
    ];
    let n = held.iter().filter(|h| h.0).count() as i16;
    let mut x = (WIDTH - n * CHIP.0 - (n - 1).max(0) * CHIP_GAP) / 2;
    for (_, symbol) in held.iter().filter(|h| h.0) {
        s.round(
            Rect::new(x, MODS_Y, CHIP.0, CHIP.1),
            Round {
                fill: Some(CREAM),
                line: Some((2, BG)),
                radius: [7; 4],
                ..Round::default()
            },
        );
        let (w, h) = (symbol.w as i16, symbol.h as i16);
        let at = (x + (CHIP.0 - w) / 2, MODS_Y + (CHIP.1 - h) / 2);
        s.mask(symbol, at, INK, false);
        x += CHIP.0 + CHIP_GAP;
    }
}

/// The computer strip. A sideways swipe slides it with the finger. Once
/// letting go would switch, the next computer snaps into place, so its name
/// can be read before deciding.
fn strip(cx: &Cx<'_>, s: &mut Scene) {
    let swipe = cx.drag.and_then(|d| Some((d, d.host?)));
    let armed = cx
        .drag
        .is_some_and(|d| d.armed && (d.host.is_some() || d.dir == Dir::Up));
    let lit = armed || cx.pressed == Some(Target::Hosts);
    s.fill(STRIP, if lit { MOSS_ON } else { MOSS });
    let host = cx.model.host;
    let Some((drag, next)) = swipe else {
        host_line(cx, s, host, HOST_X, true);
        for (side, x) in BATTERIES_X.into_iter().enumerate() {
            parts::battery(s, (x, BATTERIES_Y), cx.model.halves[side]);
        }
        return;
    };
    s.clipped(STRIP, |s| {
        if drag.armed {
            host_line(cx, s, next, HOST_X, true);
            return;
        }
        let by = drag.by;
        host_line(cx, s, host, HOST_X + by, true);
        let from = if by < 0 { SLIDE } else { -SLIDE };
        host_line(cx, s, next, HOST_X + by + from, false);
    });
}

/// A computer's name, route and state, starting at `x`. `bright` false
/// dims a ready computer too.
fn host_line(cx: &Cx<'_>, s: &mut Scene, host: u8, x: i16, bright: bool) {
    let m = cx.model;
    let link = m
        .hosts
        .get(usize::from(host))
        .map_or(HostLink::Empty, |h| h.link);
    let name = m.host_name(host);
    let route = Model::route(host);
    let route = (name.as_str() != route).then_some(route);
    let state = match link {
        HostLink::Away => Some("away"),
        HostLink::Pairing => Some("pairing"),
        HostLink::Empty => Some("empty"),
        HostLink::Connecting | HostLink::Ready => None,
    };
    let route_w = route.map_or(0, |r| GAP + art::MONO.width(r, 0, 1));
    let state_w = match (link, state) {
        (_, Some(t)) => GAP + art::SANS_SMALL.width(t, 0, 1),
        (HostLink::Connecting, None) => GAP + parts::DOTS_W,
        _ => 0,
    };
    let color = if bright && link == HostLink::Ready {
        CREAM
    } else {
        DIM
    };
    let max = HOST_END - HOST_X - route_w - state_w;
    let mut at = x;
    at += s.text_fit(
        parts::name_fonts(&name, &parts::LARGE_NAMES),
        max,
        (at, HOST_BASE),
        Align::Left,
        color,
        &name,
    );
    if let Some(r) = route {
        at += GAP + s.text(&art::MONO, (at + GAP, ROUTE_BASE), Align::Left, DIM, r);
    }
    if let Some(t) = state {
        s.text(
            &art::SANS_SMALL,
            (at + GAP, ROUTE_BASE),
            Align::Left,
            DIM,
            t,
        );
    } else if link == HostLink::Connecting {
        parts::dots(cx, s, (at + GAP, ROUTE_BASE), (CREAM, MOSS), link);
    }
}

fn side_name(side: Side) -> (&'static str, &'static str) {
    match side {
        Side::Left => ("Left", "left"),
        Side::Right => ("Right", "right"),
    }
}

fn alert_band(cx: &Cx<'_>, s: &mut Scene, alert: Alert) {
    let pressed = cx.pressed == Some(Target::Alert);
    s.fill(BAND, if pressed { AMBER_ON } else { AMBER });
    let side = side_name(alert.side);
    let mut title = heapless::String::<20>::new();
    // Two pieces, since a scene text holds at most 20 characters.
    let mut sub = ("", heapless::String::<20>::new());
    match alert.kind {
        AlertKind::Low(p) => {
            let _ = write!(title, "{} half {p}%", side.0);
            sub.0 = "charge soon";
        }
        AlertKind::Lost => {
            let _ = write!(title, "{} half lost", side.0);
            sub.0 = "searching...";
            let other = match alert.side {
                Side::Left => Side::Right,
                Side::Right => Side::Left,
            };
            if matches!(cx.model.halves[other as usize], Half::Linked(_)) {
                let _ = write!(sub.1, " {} is fine", side_name(other).1);
            }
        }
        AlertKind::BothLost => {
            let _ = title.push_str("Both halves lost");
            sub.0 = "searching...";
        }
    }
    let mid = WIDTH / 2;
    s.text(
        &art::SERIF,
        (mid, ALERT_BASE),
        Align::Center,
        AMBER_INK,
        &title,
    );
    let font = &art::SANS_SMALL;
    let x = mid - (font.width(sub.0, 0, 1) + font.width(&sub.1, 0, 1)) / 2;
    let w = s.text(font, (x, ALERT_SUB_BASE), Align::Left, AMBER_SUB, sub.0);
    s.text(
        font,
        (x + w, ALERT_SUB_BASE),
        Align::Left,
        AMBER_SUB,
        &sub.1,
    );
}

/// Both battery levels in large type, for a few seconds after a swipe down.
fn peek_band(cx: &Cx<'_>, s: &mut Scene) {
    s.fill(BAND, MOSS);
    for (i, label) in ["L", "R"].into_iter().enumerate() {
        let half = cx.model.halves[i];
        let mut text = heapless::String::<8>::new();
        let color = match (half, half.battery()) {
            (Half::Asleep, _) => {
                let _ = text.push_str("asleep");
                DIM
            }
            (Half::Lost, _) => {
                let _ = text.push_str("lost");
                AMBER
            }
            (_, Battery::Ok(p)) => {
                let _ = write!(text, "{p}%");
                CREAM
            }
            (_, Battery::Low(p)) => {
                let _ = write!(text, "{p}%");
                AMBER
            }
            (_, Battery::Unknown | Battery::Lost) => {
                let _ = text.push_str("--");
                DIM
            }
        };
        let label_w = art::MONO.width(label, 0, 1);
        let value_w = art::SANS_BIG.width(&text, 0, 1);
        let x = PEEK_CENTERS[i] - (label_w + GAP + value_w) / 2;
        s.text(&art::MONO, (x, PEEK_BASE), Align::Left, DIM, label);
        s.text(
            &art::SANS_BIG,
            (x + label_w + GAP, PEEK_BASE),
            Align::Left,
            color,
            &text,
        );
    }
}
