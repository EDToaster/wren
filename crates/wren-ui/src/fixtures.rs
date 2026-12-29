//! Sample keyboards and gestures, used to test every screen in every state
//! and by the simulator. A new screen gets all of these for free.

use core::{
    future::Future,
    pin::pin,
    task::{Context, Poll, Waker},
};

use crate::{
    Color, HEIGHT, Half, Host, HostLink, Model, Mods, Rect, Ui, WIDTH,
    panel::{STRIP_PIXELS, paint},
};

/// A [`Ui`] with a clock and a picture of what the panel shows.
pub struct Rig {
    /// The screen under test.
    pub ui: Ui,
    /// Milliseconds since start.
    pub now: u64,
    /// Panel contents, row by row, painted only through dirty rectangles.
    pub panel: Vec<Color>,
    /// Pixels painted since the last [`Rig::take_painted`].
    pub painted: usize,
}

impl Rig {
    /// Starts `screen` showing `model`, with everything settled.
    pub fn new(screen: u8, model: &Model) -> Self {
        let mut ui = Ui::new();
        ui.set_screen(screen);
        let mut rig = Self {
            ui,
            now: 100_000,
            panel: vec![Color(0); WIDTH as usize * HEIGHT as usize],
            painted: 0,
        };
        rig.set(model);
        rig.run(10_000);
        rig
    }
    /// Reports a new state of the keyboard.
    pub fn set(&mut self, model: &Model) {
        self.ui.set_model(model, self.now);
        self.settle();
    }
    /// Draws and paints whatever is due.
    pub fn settle(&mut self) -> Option<u64> {
        let wake = self.ui.refresh(self.now);
        while let Some(area) = self.ui.next_area(STRIP_PIXELS) {
            let mut wire = [0; STRIP_PIXELS * 2];
            let len = {
                let job = pin!(paint(&self.ui, area, &mut wire, async || {}));
                let Poll::Ready(len) = job.poll(&mut Context::from_waker(Waker::noop())) else {
                    unreachable!("only the caller's yields wait")
                };
                len
            };
            let w = area.w as usize;
            let mut plain = [Color(0); WIDTH as usize];
            for (y, bytes) in (area.y..).zip(wire[..len].chunks_exact(w * 2)) {
                let at = y as usize * WIDTH as usize + area.x as usize;
                let row = &mut self.panel[at..at + w];
                for (px, b) in row.iter_mut().zip(bytes.as_chunks().0) {
                    *px = Color(u16::from_be_bytes(*b));
                }
                // Repeated rows are copied. That must never show.
                self.ui.paint_row(area, y, &mut plain[..w]);
                assert_eq!(*row, plain[..w], "row {y} of {area:?}");
            }
            self.painted += area.w as usize * area.h as usize;
        }
        if self.ui.backlight(self.now) != 0 {
            self.ui.light_on(self.now);
        }
        wake
    }
    /// Lets `ms` pass, waking only when the screen asks to. Returns how many
    /// times it did.
    pub fn run(&mut self, ms: u64) -> usize {
        let end = self.now + ms;
        let mut wakes = 0;
        while let Some(t) = self.settle().filter(|t| *t <= end) {
            assert!(t > self.now, "a screen asked to be woken in the past");
            self.now = t;
            wakes += 1;
        }
        self.now = end;
        self.settle();
        wakes
    }
    /// Puts the finger down, or moves it.
    pub fn press(&mut self, x: i16, y: i16) {
        self.ui.touch(Some((x, y)), self.now);
        self.settle();
    }
    /// Lifts the finger.
    pub fn lift(&mut self) {
        self.ui.touch(None, self.now);
        self.settle();
    }
    /// A quick tap.
    pub fn tap(&mut self, x: i16, y: i16) {
        self.press(x, y);
        self.run(60);
        self.lift();
    }
    /// A tap in the middle of a rectangle.
    pub fn tap_in(&mut self, r: Rect) {
        self.tap(r.x + r.w / 2, r.y + r.h / 2);
    }
    /// A swipe across the middle, by `dx` or `dy`.
    pub fn swipe(&mut self, dx: i16, dy: i16) {
        self.drag(dx, dy);
        self.lift();
    }
    /// The same, with the finger still down at the end.
    pub fn drag(&mut self, dx: i16, dy: i16) {
        let (x, y) = (WIDTH / 2 - dx / 2, HEIGHT / 2 - dy / 2);
        for i in 0..=8 {
            self.press(x + dx * i / 8, y + dy * i / 8);
            self.run(12);
        }
    }
    /// Pixels painted since the last call.
    pub fn take_painted(&mut self) -> usize {
        core::mem::take(&mut self.painted)
    }
}

fn host(name: &str, link: HostLink) -> Host {
    Host {
        name: name.try_into().unwrap_or_default(),
        link,
    }
}

/// Two charged halves and four computers, one place still free.
pub fn typical() -> Model {
    Model {
        layer_count: 4,
        layer_names: ["Base", "Nav", "Num", "Sys", "", "", "", ""]
            .map(|n| n.try_into().unwrap_or_default()),
        hosts: [
            host("Desktop", HostLink::Ready),
            host("MacBook", HostLink::Ready),
            host("iPad", HostLink::Ready),
            host("Phone", HostLink::Away),
            host("", HostLink::Empty),
        ],
        halves: [Half::Linked(Some(82)), Half::Linked(Some(64))],
        ..Model::default()
    }
}

type Setup = fn(u8) -> Rig;

fn with(screen: u8, change: impl FnOnce(&mut Model)) -> Rig {
    let mut m = typical();
    change(&mut m);
    Rig::new(screen, &m)
}

/// Every state worth looking at, by name.
pub static STATES: &[(&str, Setup)] = &[
    ("base", |s| with(s, |_| {})),
    ("nav-locked", |s| with(s, |m| (m.layer, m.locked) = (1, 1))),
    ("num-held", |s| with(s, |m| m.layer = 2)),
    ("layer-7-of-8", |s| {
        with(s, |m| (m.layer, m.layer_count) = (7, 8))
    }),
    ("one-layer", |s| with(s, |m| m.layer_count = 1)),
    ("layer-without-keys", |s| {
        with(s, |m| (m.layer, m.layer_count) = (6, 4))
    }),
    ("bluetooth", |s| with(s, |m| m.host = 1)),
    ("connecting", |s| {
        with(s, |m| {
            m.host = 1;
            m.hosts[1].link = HostLink::Connecting;
        })
    }),
    ("connecting-starts", |s| {
        let mut r = with(s, |_| {});
        let mut m = typical();
        m.host = 1;
        m.hosts[1].link = HostLink::Connecting;
        r.set(&m);
        r.run(500);
        r
    }),
    ("away", |s| with(s, |m| m.host = 3)),
    ("mods", |s| {
        with(s, |m| {
            m.mods = Mods {
                ctrl: true,
                shift: true,
                alt: true,
                gui: true,
            }
        })
    }),
    ("typing", |s| {
        let mut r = with(s, |_| {});
        let mut m = typical();
        for i in 0..24 {
            m.keys = 1 << (i * 7 % 36) | 1 << 38;
            r.set(&m);
            r.run(110);
            m.keys = 0;
            r.set(&m);
            r.run(60);
        }
        m.keys = 1 << 14 | 1 << 20;
        r.set(&m);
        r
    }),
    ("battery-peek", |s| {
        let mut r = with(s, |_| {});
        r.swipe(0, 90);
        r.run(400);
        r
    }),
    ("battery-full", |s| {
        let mut r = with(s, |m| m.halves = [Half::Linked(Some(100)); 2]);
        r.swipe(0, 90);
        r
    }),
    ("battery-unknown", |s| {
        let mut r = with(s, |m| m.halves = [Half::Linked(None), Half::Asleep]);
        r.swipe(0, 90);
        r
    }),
    ("left-low", |s| {
        with(s, |m| m.halves[0] = Half::Linked(Some(9)))
    }),
    ("right-low-dismissed", |s| {
        let mut r = with(s, |m| m.halves[1] = Half::Linked(Some(5)));
        if let Some((area, _)) =
            r.ui.scene()
                .targets()
                .iter()
                .find(|t| t.1 == crate::Target::Alert)
                .copied()
        {
            r.tap_in(area);
        }
        r
    }),
    ("right-lost", |s| {
        let mut r = with(s, |_| {});
        let mut m = typical();
        m.halves[1] = Half::Lost;
        r.set(&m);
        r.run(6000);
        r
    }),
    ("both-lost", |s| with(s, |m| m.halves = [Half::Lost; 2])),
    ("searching", |s| {
        with(s, |m| m.halves = [Half::Searching; 2])
    }),
    ("fresh", |s| Rig::new(s, &Model::default())),
    ("long-names", |s| {
        with(s, |m| {
            for h in &mut m.hosts {
                *h = host("WWWWWWWWWW", HostLink::Ready);
            }
            for l in &mut m.layer_names {
                *l = "WWWWWW".try_into().unwrap_or_default();
            }
        })
    }),
    ("swipe-next", |s| {
        let mut r = with(s, |_| {});
        r.drag(-30, 0);
        r
    }),
    ("swipe-armed", |s| {
        let mut r = with(s, |_| {});
        r.drag(80, 0);
        r
    }),
    ("switcher", |s| {
        let mut r = with(s, |_| {});
        r.swipe(0, -90);
        r.run(600);
        r
    }),
    ("switcher-bt2", |s| {
        let mut r = with(s, |m| m.host = 2);
        r.swipe(0, -90);
        r.run(600);
        r
    }),
    ("switcher-page-2", |s| {
        let mut r = with(s, |_| {});
        r.swipe(0, -90);
        r.swipe(-90, 0);
        r.run(600);
        r
    }),
    ("switcher-pairing", |s| {
        let mut r = with(s, |_| {});
        r.swipe(0, -90);
        r.swipe(-90, 0);
        let mut m = typical();
        m.hosts[4].link = HostLink::Pairing;
        r.set(&m);
        r.run(600);
        r
    }),
    ("switcher-long-names", |s| {
        let mut r = with(s, |m| {
            for h in &mut m.hosts {
                *h = host("WWWWWWWWWW", HostLink::Ready);
            }
        });
        r.swipe(0, -90);
        r.run(600);
        r
    }),
];
