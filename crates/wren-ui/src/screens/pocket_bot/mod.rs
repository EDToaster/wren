use crate::{Color, Cx, Rect, Scene, Screen, Target};

pub struct PocketBot;

impl Screen for PocketBot {
    fn name(&self) -> &'static str {
        "Pocket Bot"
    }
    fn draw(&self, cx: &Cx<'_>, s: &mut Scene) {
        s.background(Color::hex(0x161d17));
        s.fill(
            Rect::new(i16::from(cx.model.layer) * 60, 0, 60, 160),
            Color::hex(0x8cc09a),
        );
        s.touch(Rect::new(0, 0, 280, 160), Target::Layer);
        s.touch(Rect::new(0, 160, 280, 80), Target::Hosts);
    }
}
