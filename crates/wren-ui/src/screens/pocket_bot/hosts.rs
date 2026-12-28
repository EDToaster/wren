use super::{
    BG, CREAM, GOLD, INK, MINT, PAIR_BLINK, PAPER, RED, SILK, STAGE, Theme,
    art::{LARGE, NAME},
};
use crate::{Align, Color, Cx, HEIGHT, HostLink, Model, Rect, Round, Scene, Target, WIDTH};

const BAR: Rect = Rect::new(14, 168, 252, 62);
const SHORT_BAR: Rect = Rect::new(0, 60, WIDTH, 60);
const TOP: Rect = Rect::new(20, 14, 240, 66);
const MIDDLE: Rect = Rect::new(12, 87, 256, 66);
const LEFT: Rect = Rect::new(20, 160, 118, 66);
const RIGHT: Rect = Rect::new(144, 160, 116, 66);
const TILE: Color = Color::hex(0x222630);
const LINE: Color = Color::hex(0x3e4659);
const WAIT: Color = Color::hex(0xffd04d);
const QUIET: Color = Color::hex(0xaeb9cf);

pub(super) fn bar(cx: &Cx<'_>, s: &mut Scene, theme: Theme) {
    let compact = cx.alert.is_some();
    let area = if compact { SHORT_BAR } else { BAR };
    let hit = if compact {
        SHORT_BAR
    } else {
        Rect::new(0, STAGE.h, WIDTH, HEIGHT - STAGE.h)
    };
    s.touch(hit, Target::Hosts);

    let drag = cx.drag.filter(|d| d.host.is_some());
    let h = drag.and_then(|d| d.host).unwrap_or(cx.model.host);
    let link = cx
        .model
        .hosts
        .get(usize::from(h))
        .map_or(HostLink::Empty, |host| host.link);
    let waiting = matches!(link, HostLink::Connecting | HostLink::Pairing);
    let away = matches!(link, HostLink::Away | HostLink::Empty);
    let accent = if cx.model.layer == 0 {
        MINT
    } else {
        theme.stage
    };
    let normal = if cx.model.layer == 0 { LINE } else { accent };
    let (bg, edge) = if cx.pressed == Some(Target::Hosts) {
        (Color::hex(0x2a2f40), PAPER)
    } else if drag.is_some_and(|d| d.armed) {
        (Color::hex(0x1e3328), MINT)
    } else if waiting {
        (TILE, WAIT)
    } else if away {
        (Color::hex(0x331e26), RED)
    } else if compact {
        (BG, BG)
    } else {
        (TILE, normal)
    };
    s.round(
        area,
        Round {
            fill: Some(bg),
            line: Some((3, edge)),
            dashed: waiting && drag.is_none(),
            radius: if compact { [0; 4] } else { [12, 12, 30, 30] },
        },
    );
    // Waiting shows steadily once the first few seconds are over.
    let route = if waiting && (!cx.fresh(cx.link_age) || cx.blink(260)) {
        WAIT
    } else if away {
        RED
    } else {
        accent
    };
    let dx = drag.map_or(0, |d| (d.by / 8).clamp(-5, 5));
    bar_label(s, area, h, &cx.model.host_name(h), dx, bg, route);
}

fn bar_label(s: &mut Scene, area: Rect, h: u8, name: &str, dx: i16, bg: Color, route: Color) {
    let compact = area == SHORT_BAR;
    let plug = h == 0 && !compact;
    let proto = Model::route(h);
    let label_w = if plug { 24 } else { SILK.width(proto, -3, 3) };
    let max = area.w - label_w - if compact { 48 } else { 26 };
    // Tighten only letters and digits; some punctuation has no room to spare.
    let (font, spacing) = if !compact && LARGE.width(name, 0, 1) <= max {
        (&LARGE, 0)
    } else if !compact
        && name.bytes().all(|c| c.is_ascii_alphanumeric())
        && LARGE.width(name, -3, 1) <= max
    {
        (&LARGE, -3)
    } else {
        (&NAME, 0)
    };
    let width = font.width(name, spacing, 1).min(max);
    let x = (WIDTH - width - label_w - 8) / 2 + dx;
    let y = area.y + area.h / 2;
    if plug {
        s.fill(Rect::new(x + 6, y - 17, 12, 12), route);
        s.fill(Rect::new(x + 9, y - 14, 6, 6), bg);
        s.fill(Rect::new(x + 3, y - 5, 18, 15), route);
        s.fill(Rect::new(x + 9, y + 10, 6, 6), route);
    } else {
        s.text_with(&SILK, (x, y + 8), Align::Left, route, proto, -3, 3);
    }
    s.text_fit_with(
        &[font],
        max,
        (x + label_w + 8, y + i16::from(font.cap) / 2 - 1),
        Align::Left,
        PAPER,
        name,
        spacing,
        1,
    );
}

pub(super) fn switcher(cx: &Cx<'_>, s: &mut Scene) {
    if cx.page == 0 {
        computer(cx, s, TOP, 0);
        computer(cx, s, MIDDLE, 1);
        computer(cx, s, LEFT, 2);
        navigation(cx, s, RIGHT, Target::Page(1), "NEXT >", "BT3-4");
    } else {
        computer(cx, s, TOP, 3);
        computer(cx, s, MIDDLE, 4);
        navigation(cx, s, LEFT, Target::Page(0), "< PREV", "P1");
        navigation(cx, s, RIGHT, Target::Home, "BACK", "");
    }
}

fn tile(cx: &Cx<'_>, s: &mut Scene, area: Rect, target: Target, mut style: Round) -> Rect {
    s.touch(area, target);
    let mut r = area;
    if cx.pressed == Some(target) {
        r.y += 2;
        style.line = Some((4, PAPER));
        style.dashed = false;
    }
    style.radius = match area {
        TOP => [28, 28, 10, 10],
        LEFT => [10, 10, 10, 28],
        RIGHT => [10, 10, 28, 10],
        _ => [12; 4],
    };
    s.round(r, style);
    r
}

fn computer(cx: &Cx<'_>, s: &mut Scene, area: Rect, h: u8) {
    let link = cx.model.hosts[usize::from(h)].link;
    let selected = cx.model.host == h;
    let waiting = matches!(link, HostLink::Pairing | HostLink::Connecting);
    let empty = link == HostLink::Empty && h != 0;
    let (bg, line, text, route) = if waiting {
        (Color::hex(0x2d2414), WAIT, WAIT, WAIT)
    } else if empty {
        (Color::hex(0x171a21), Color::hex(0x556078), QUIET, QUIET)
    } else if selected {
        (MINT, Color::hex(0xd9ffe9), INK, INK)
    } else {
        (TILE, LINE, PAPER, GOLD)
    };
    let r = tile(
        cx,
        s,
        area,
        Target::Host(h),
        Round {
            fill: Some(bg),
            line: Some((3, line)),
            dashed: waiting || empty,
            ..Round::default()
        },
    );
    let name = cx.model.host_name(h);
    let label = if empty {
        "Pair"
    } else if link == HostLink::Pairing {
        if cx.blink(PAIR_BLINK) {
            "Wait."
        } else {
            "Wait"
        }
    } else {
        &name
    };
    let small = area == LEFT;
    let center = r.x + r.w / 2;
    let (proto, align, at, width) = if small {
        (
            (center, r.y + 24),
            Align::Center,
            (center, r.y + 53),
            r.w - 16,
        )
    } else {
        (
            (r.right() - 17, r.y + 41),
            Align::Right,
            (r.x + 16, r.y + 42),
            r.w - 88,
        )
    };
    let route_color = if link == HostLink::Connecting && cx.fresh(cx.link_age) && cx.blink(260) {
        PAPER
    } else {
        route
    };
    s.text_with(&SILK, proto, align, route_color, Model::route(h), -2, 3);
    if matches!(link, HostLink::Away | HostLink::Empty) && !empty {
        let x = if small { center - 34 } else { proto.0 - 61 };
        s.fill(
            Rect::new(x, proto.1 - 11, 7, 7),
            if selected { INK } else { RED },
        );
    }
    s.text_fit(
        &[&NAME],
        width,
        at,
        if small { Align::Center } else { Align::Left },
        text,
        label,
    );
}

fn navigation(cx: &Cx<'_>, s: &mut Scene, area: Rect, target: Target, title: &str, subtitle: &str) {
    let other_page = target != Target::Home && (cx.model.host >= 3) == (cx.page == 0);
    let (bg, line) = if target == Target::Home {
        (Color::hex(0x1e242e), Color::hex(0x556078))
    } else {
        (Color::hex(0x2b2418), if other_page { MINT } else { GOLD })
    };
    let r = tile(
        cx,
        s,
        area,
        target,
        Round {
            fill: Some(bg),
            line: Some((3, line)),
            ..Round::default()
        },
    );
    let x = r.x + r.w / 2;
    let y = r.y + if subtitle.is_empty() { 41 } else { 30 };
    s.text_with(&SILK, (x, y), Align::Center, CREAM, title, -2, 3);
    if !subtitle.is_empty() {
        let sub = if other_page {
            Model::route(cx.model.host)
        } else {
            subtitle
        };
        s.text_with(&SILK, (x, r.y + 54), Align::Center, line, sub, -2, 3);
    }
}
