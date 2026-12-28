use crate::{Align, Color, Cx, HostLink, Rect, Scene, Screen, Target, View};

mod art;

pub struct Starter;

const INK: Color = Color::hex(0x151e29);
const PAPER: Color = Color::hex(0xfdf3d4);
const BLUE: Color = Color::hex(0x95c8ed);

/// A filled button with a label and, if `note` is not empty, a second line.
fn button(
    s: &mut Scene,
    cx: &Cx<'_>,
    area: Rect,
    target: Target,
    (label, note): (&str, &str),
    fill: Color,
) {
    let pressed = cx.pressed == Some(target);
    let ink = if pressed { fill } else { INK };
    s.fill(area, if pressed { INK } else { fill });
    let x = area.x + area.w / 2;
    let y = area.y + area.h / 2 + if note.is_empty() { 7 } else { -4 };
    s.text_fit(
        &[&art::LABEL],
        area.w - 20,
        (x, y),
        Align::Center,
        ink,
        label,
    );
    s.text_fit(
        &[&art::LABEL],
        area.w - 20,
        (x, y + 24),
        Align::Center,
        ink,
        note,
    );
    s.touch(area, target);
}

/// What a computer is doing, in words. Every design has to show these: a
/// tap on a free place starts pairing, which the person must be able to see.
fn status(link: HostLink) -> &'static str {
    match link {
        HostLink::Ready => "",
        HostLink::Connecting => "connecting",
        HostLink::Away => "away",
        HostLink::Pairing => "pairing",
        HostLink::Empty => "free",
    }
}

impl Screen for Starter {
    fn name(&self) -> &'static str {
        "Starter"
    }

    fn draw(&self, cx: &Cx<'_>, s: &mut Scene) {
        let m = cx.model;
        s.background(INK);
        match cx.view {
            View::Home => {
                let layer = m.layer_name(m.layer);
                let host = m.host_name(m.host);
                button(
                    s,
                    cx,
                    Rect::new(0, 0, 280, 118),
                    Target::Layer,
                    (&layer, ""),
                    PAPER,
                );
                button(
                    s,
                    cx,
                    Rect::new(0, 122, 280, 118),
                    Target::Hosts,
                    (&host, status(m.link())),
                    BLUE,
                );
                if cx.alert.is_some() {
                    button(
                        s,
                        cx,
                        Rect::new(0, 88, 280, 64),
                        Target::Alert,
                        ("Check halves", ""),
                        Color::hex(0xff967d),
                    );
                }
            }
            View::Switcher => {
                for i in 0..5 {
                    let area = Rect::new(i as i16 % 2 * 140, i as i16 / 2 * 80, 138, 78);
                    let host = i as u8;
                    let fill = if m.host == host { BLUE } else { PAPER };
                    let label = (&*m.host_name(host), status(m.hosts[i].link));
                    button(s, cx, area, Target::Host(host), label, fill);
                }
                button(
                    s,
                    cx,
                    Rect::new(140, 160, 138, 78),
                    Target::Home,
                    ("Back", ""),
                    BLUE,
                );
            }
        }
    }
}
