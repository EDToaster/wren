//! The computer switcher: the current computer on a cream row at the top
//! with the wren, the other four in a grid below, free places last.

use super::{BG, CREAM, CREAM_ON, DIM, INK, LEAF, MOSS, MOSS_ON, art, parts, wren};
use crate::{Align, Color, Cx, HOSTS, HostLink, Model, Rect, Round, Scene, Target, WIDTH};

const TOP: Rect = Rect::new(6, 6, WIDTH - 12, 66);
const TOP_RADIUS: [u8; 4] = [30, 30, 6, 6];
const TOP_WREN: (i16, i16) = (20, 17);
const TOP_NAME_X: i16 = 78;
const TOP_BASE: i16 = 51;
/// Route text on cream.
const TOP_ROUTE: Color = Color::hex(0x4a5a47);
const GAP: i16 = 8;

/// The grid below the top row; the bottom corners follow the panel's.
const CELLS: [(Rect, [u8; 4]); HOSTS - 1] = [
    (Rect::new(6, 78, 132, 75), [6; 4]),
    (Rect::new(142, 78, 132, 75), [6; 4]),
    (Rect::new(6, 157, 132, 75), [6, 6, 6, 30]),
    (Rect::new(142, 157, 132, 75), [6, 6, 30, 6]),
];
const CELL_NAME_DY: i16 = 34;
const CELL_ROUTE_DY: i16 = 62;
const CELL_PAD: i16 = 4;
/// Outline of a free place.
const FREE_LINE: Color = Color::hex(0x5d6e5f);
/// A free place under the finger.
const FREE_ON: Color = Color::hex(0x1d261e);

pub fn draw(cx: &Cx<'_>, s: &mut Scene) {
    s.background(BG);
    current(cx, s);
    let m = cx.model;
    let free = |h: u8| {
        matches!(
            m.hosts[usize::from(h)].link,
            HostLink::Empty | HostLink::Pairing
        )
    };
    let others = (0..HOSTS as u8).filter(|h| *h != m.host);
    let order = others
        .clone()
        .filter(|h| !free(*h))
        .chain(others.filter(|h| free(*h)));
    for (host, (r, radius)) in order.zip(CELLS) {
        if free(host) {
            free_cell(cx, s, host, r, radius);
        } else {
            cell(cx, s, host, r, radius);
        }
        s.touch(r, Target::Host(host));
    }
}

fn current(cx: &Cx<'_>, s: &mut Scene) {
    let m = cx.model;
    let target = Target::Host(m.host);
    let pressed = cx.pressed == Some(target);
    s.round(
        TOP,
        Round {
            fill: Some(if pressed { CREAM_ON } else { CREAM }),
            radius: TOP_RADIUS,
            ..Round::default()
        },
    );
    let pairing = m.hosts.iter().any(|h| h.link == HostLink::Pairing);
    let bob = if pairing && cx.blink(2 * parts::PAIR_STEP) {
        4
    } else {
        0
    };
    wren::draw(s, (TOP_WREN.0, TOP_WREN.1 - bob), wren::DARK, false);
    let name = m.host_name(m.host);
    let route = Model::route(m.host);
    let route_w = GAP + art::MONO.width(route, 0, 1);
    let max = TOP.right() - 14 - TOP_NAME_X - route_w;
    let w = s.text_fit(
        parts::name_fonts(&name, &parts::LARGE_NAMES),
        max,
        (TOP_NAME_X, TOP_BASE),
        Align::Left,
        INK,
        &name,
    );
    if name.as_str() != route {
        s.text(
            &art::MONO,
            (TOP_NAME_X + w + GAP, TOP_BASE),
            Align::Left,
            TOP_ROUTE,
            route,
        );
    }
    s.touch(TOP, target);
}

fn cell(cx: &Cx<'_>, s: &mut Scene, host: u8, r: Rect, radius: [u8; 4]) {
    let pressed = cx.pressed == Some(Target::Host(host));
    s.round(
        r,
        Round {
            fill: Some(if pressed { MOSS_ON } else { MOSS }),
            radius,
            ..Round::default()
        },
    );
    let m = cx.model;
    let name = m.host_name(host);
    let mid = r.x + r.w / 2;
    s.text_fit(
        parts::name_fonts(&name, &parts::NAMES),
        r.w - 2 * CELL_PAD,
        (mid, r.y + CELL_NAME_DY),
        Align::Center,
        CREAM,
        &name,
    );
    let waiting = m.hosts[usize::from(host)].link == HostLink::Connecting;
    route_line(
        cx,
        s,
        host,
        (mid, r.y + CELL_ROUTE_DY),
        waiting.then_some((CREAM, MOSS)),
    );
}

fn free_cell(cx: &Cx<'_>, s: &mut Scene, host: u8, r: Rect, radius: [u8; 4]) {
    let pressed = cx.pressed == Some(Target::Host(host));
    let pairing = cx.model.hosts[usize::from(host)].link == HostLink::Pairing;
    s.round(
        r,
        Round {
            fill: pressed.then_some(FREE_ON),
            line: Some((2, if pairing { LEAF } else { FREE_LINE })),
            radius,
            dashed: !pairing,
        },
    );
    let mid = r.x + r.w / 2;
    let (text, color) = if pairing {
        ("Pairing", LEAF)
    } else {
        ("Pair", DIM)
    };
    s.text(
        &art::SANS,
        (mid, r.y + CELL_NAME_DY),
        Align::Center,
        color,
        text,
    );
    route_line(
        cx,
        s,
        host,
        (mid, r.y + CELL_ROUTE_DY),
        pairing.then_some((LEAF, BG)),
    );
}

/// The route centred on `mid`, followed by waiting dots in `dots` colours.
fn route_line(
    cx: &Cx<'_>,
    s: &mut Scene,
    host: u8,
    (mid, base): (i16, i16),
    dots: Option<(Color, Color)>,
) {
    let route = Model::route(host);
    let w = art::MONO.width(route, 0, 1);
    let total = w + dots.map_or(0, |_| GAP + parts::DOTS_W);
    let x = mid - total / 2;
    s.text(&art::MONO, (x, base), Align::Left, DIM, route);
    if let Some(colors) = dots {
        let link = cx.model.hosts[usize::from(host)].link;
        parts::dots(cx, s, (x + w + GAP, base), colors, link);
    }
}
