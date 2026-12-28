use crate::{Align, Color, Cx, Rect, Scene, Screen, Target, View};

mod art;

pub struct Starter;

const INK: Color = Color::hex(0x151e29);
const PAPER: Color = Color::hex(0xfdf3d4);
const BLUE: Color = Color::hex(0x95c8ed);

fn button(s: &mut Scene, cx: &Cx<'_>, area: Rect, target: Target, label: &str, fill: Color) {
    let pressed = cx.pressed == Some(target);
    s.fill(area, if pressed { INK } else { fill });
    s.text_fit(
        &[&art::LABEL],
        area.w - 20,
        (area.x + area.w / 2, area.y + area.h / 2 + 7),
        Align::Center,
        if pressed { fill } else { INK },
        label,
    );
    s.touch(area, target);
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
                    &layer,
                    PAPER,
                );
                button(
                    s,
                    cx,
                    Rect::new(0, 122, 280, 118),
                    Target::Hosts,
                    &host,
                    BLUE,
                );
                if cx.alert.is_some() {
                    button(
                        s,
                        cx,
                        Rect::new(0, 88, 280, 64),
                        Target::Alert,
                        "Check halves",
                        Color::hex(0xff967d),
                    );
                }
            }
            View::Switcher => {
                for i in 0..5 {
                    let area = Rect::new(i % 2 * 140, i / 2 * 80, 138, 78);
                    let host = i as u8;
                    let fill = if m.host == host { BLUE } else { PAPER };
                    button(s, cx, area, Target::Host(host), &m.host_name(host), fill);
                }
                button(
                    s,
                    cx,
                    Rect::new(140, 160, 138, 78),
                    Target::Home,
                    "Back",
                    BLUE,
                );
            }
        }
    }
}
