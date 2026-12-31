//! [`Ui`]: gestures, timers, alerts and the switcher, shared by all screens.

use core::cell::Cell;

use crate::{
    Battery, Color, HOSTS, Half, HostLink, LAYERS, Model, Names, Rect, SCREENS, Scene, Side,
    Status, Target, model::neighbour, scene::Shown,
};

/// Finger movement that turns a touch into a swipe, in pixels.
const SWIPE_START: i16 = 9;
/// Movement at which letting go acts on the swipe.
const SWIPE_COMMIT: i16 = 44;
const HOLD_MS: u64 = 520;
/// Longer than [`HOLD_MS`]: it changes the whole look of the screen, or
/// starts replacing a computer.
const HOLD_SCREEN_MS: u64 = 900;
const SWITCHER_MS: u64 = 9_000;
const PEEK_MS: u64 = 3_200;
/// A tapped key stays lit at least this long, so quick taps are seen.
const KEY_MS: u64 = 90;
/// A half that drops out briefly is not worth a warning.
const LOST_MS: u64 = 4_000;
/// A low battery warning ends only above this level, so it does not
/// flicker at the threshold.
const RECOVERED: u8 = Battery::LOW + 5;
/// How long a lasting state (connecting, a warning) may animate before it
/// holds still.
const FRESH_MS: u64 = 3_000;
/// Between animation frames.
const FRAME_MS: u64 = 16;
/// Typing speed is averaged over this many half seconds.
const WPM_SLOTS: usize = 10;

/// Something the firmware has to do.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Command {
    /// Type to this computer: 0 for USB, 1 to 4 for Bluetooth.
    SelectHost(u8),
    /// Let a new computer pair in this Bluetooth place, or give the one
    /// waiting there its full time again.
    Pair(u8),
    /// Stop waiting for a new computer, wherever that is. Nothing happens
    /// if no place is waiting.
    StopPairing,
    /// Lock this layer; 0 returns to the base layer.
    LockLayer(u8),
    /// The person picked this screen design; remember it.
    SaveScreen(u8),
    /// A touch woke the dark screen: someone is there and may want the
    /// halves found again.
    Wake,
}

/// Which of the two views is open.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum View {
    /// Layer, computer and batteries.
    Home,
    /// The list of computers.
    Switcher,
}

/// Where a swipe is heading.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Dir {
    /// Next.
    Left,
    /// Previous.
    Right,
    /// Open the switcher.
    Up,
    /// Show the batteries, or close the switcher.
    Down,
}

/// A swipe in progress.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Drag {
    /// Where it is heading.
    pub dir: Dir,
    /// Finger movement along that axis in pixels, signed.
    pub by: i16,
    /// Letting go now acts on it.
    pub armed: bool,
    /// The computer a sideways swipe on [`View::Home`] switches to.
    pub host: Option<u8>,
}

/// Why a warning is showing.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum AlertKind {
    /// The battery is at this many percent.
    Low(u8),
    /// The half stopped answering.
    Lost,
    /// Neither half answers; the side means nothing.
    BothLost,
}

/// A warning about one half.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Alert {
    /// Which half.
    pub side: Side,
    /// What is wrong.
    pub kind: AlertKind,
}

/// Everything a screen may look at while drawing.
pub struct Cx<'a> {
    /// The keyboard.
    pub model: &'a Model,
    /// Which view to draw.
    pub view: View,
    /// Page of the switcher, below [`Screen::switcher_pages`](crate::Screen::switcher_pages).
    pub page: u8,
    /// The target under the finger, for touch feedback.
    pub pressed: Option<Target>,
    /// The finger, for art that looks at it.
    pub finger: Option<(i16, i16)>,
    /// The swipe in progress.
    pub drag: Option<Drag>,
    /// Battery levels were asked for.
    pub peek: bool,
    /// The warning to show.
    pub alert: Option<Alert>,
    /// Keys to light: held now or tapped a moment ago.
    pub keys: u64,
    wpm: u8,
    /// The layer before the current one, for transitions.
    pub last_layer: u8,
    /// Milliseconds since the layer changed.
    pub layer_age: u64,
    /// Milliseconds since the computer changed.
    pub host_age: u64,
    /// Milliseconds since the finger last went down.
    pub touch_age: u64,
    /// Milliseconds since the computer, or the link of any computer, changed.
    pub link_age: u64,
    /// Milliseconds since `alert` changed.
    pub alert_age: u64,
    now: u64,
    wake: Cell<u64>,
    /// `wpm` was looked at, so its changes need frames.
    wpm_read: Cell<bool>,
}

impl Cx<'_> {
    /// Typing speed in words a minute. It changes every half second while
    /// typing, so screens that call this are drawn that often.
    pub fn wpm(&self) -> u8 {
        self.wpm_read.set(true);
        self.wpm
    }

    fn wake_in(&self, ms: u64) {
        self.wake.set(self.wake.get().min(self.now + ms));
    }

    /// Progress of an animation that began `age` ms ago and runs for `ms`:
    /// 0 to 255 with a soft landing, or `None` once it is over. Asks for the
    /// next frame by itself.
    pub fn tween(&self, age: u64, ms: u64) -> Option<i32> {
        if age >= ms {
            return None;
        }
        self.wake_in(FRAME_MS.min(ms - age));
        let left = 256 - (age * 256 / ms) as i32;
        Some(255 - ((left * left * left) >> 16).min(255))
    }

    /// Alternates every `ms`: `false`, `true`, `false`, and so on. Only call
    /// it while the blinking thing is visible; each change costs a redraw.
    /// `blink(0)` is always `false`.
    pub fn blink(&self, ms: u64) -> bool {
        if ms == 0 {
            return false;
        }
        self.wake_in(ms - self.now % ms);
        self.now / ms % 2 == 1
    }

    /// `true` for `on` ms once every `every` ms. `pulse(0, _)` is always
    /// `false`.
    pub fn pulse(&self, every: u64, on: u64) -> bool {
        if every == 0 || on == 0 {
            return false;
        }
        let t = self.now % every;
        self.wake_in(if t < on { on - t } else { every - t });
        t < on
    }

    /// Whether a state that began `age` ms ago, such as `link_age` or
    /// `alert_age`, is new enough to animate. Asks for a frame when it stops
    /// being so, for the still picture.
    pub fn fresh(&self, age: u64) -> bool {
        if age >= FRESH_MS {
            return false;
        }
        self.wake_in(FRESH_MS - age);
        true
    }

    /// The layer is locked from the screen rather than held on a key.
    pub fn is_locked(&self) -> bool {
        self.model.locked != 0 && self.model.locked == self.model.layer
    }
}

struct Finger {
    start: (i16, i16),
    now: (i16, i16),
    at: u64,
    target: Option<Target>,
    /// What the screen showed when the finger went down: a touch means that.
    seen: Seen,
    seen_alert: Option<Alert>,
    sideways: Option<bool>,
    /// Already acted on as a hold, or only woke the screen.
    spent: bool,
}

/// What a tap, hold or swipe looks at in the model, as it was drawn.
#[derive(Clone, Copy)]
struct Seen {
    locked: u8,
    layer_count: u8,
    host: u8,
    links: [HostLink; HOSTS],
}

impl Seen {
    fn of(model: &Model) -> Self {
        Self {
            locked: model.locked,
            layer_count: model.layer_count,
            host: model.host,
            links: model.links(),
        }
    }

    fn link(&self, host: u8) -> Option<HostLink> {
        self.links.get(usize::from(host)).copied()
    }
}

/// What a tap, hold or swipe does, worked out from one state of the screen.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Act {
    Open,
    Close,
    Peek,
    Page(u8),
    Send(Command),
    /// Close the list, switching to this computer first if given.
    Choose(Option<u8>),
    Dismiss(Option<(Side, AlertKind)>),
    Nothing,
}

/// Warnings about one half.
#[derive(Clone, Copy, Default)]
struct HalfWatch {
    lost_at: Option<u64>,
    /// The warning about losing it was dismissed; until it links again.
    lost_dismissed: bool,
    /// Last known level while the battery is low, until it recovers.
    low: Option<u8>,
    /// The low battery warning was dismissed; until it recovers.
    low_dismissed: bool,
}

impl HalfWatch {
    fn update(&mut self, half: Half, now: u64) {
        if half == Half::Lost {
            self.lost_at.get_or_insert(now);
        } else {
            self.lost_at = None;
        }
        if let Half::Linked(level) = half {
            self.lost_dismissed = false;
            match level {
                Some(p) if p <= Battery::LOW || (self.low.is_some() && p <= RECOVERED) => {
                    self.low = Some(p);
                }
                Some(_) => {
                    self.low = None;
                    self.low_dismissed = false;
                }
                // Asleep, searching or an unknown level changes nothing.
                None => {}
            }
        }
    }

    fn lost(&self, now: u64) -> bool {
        !self.lost_dismissed && self.lost_at.is_some_and(|t| now >= t + LOST_MS)
    }

    fn low(&self) -> Option<u8> {
        self.low.filter(|_| !self.low_dismissed)
    }
}

/// What a warning is about, whatever the level.
fn topic(alert: Option<Alert>) -> Option<(Side, AlertKind)> {
    alert.map(|a| match a.kind {
        AlertKind::Low(_) => (a.side, AlertKind::Low(0)),
        kind => (a.side, kind),
    })
}

/// The screen of one dongle: feed it the model and touches, then paint.
///
/// ```text
/// set_model / touch -> refresh -> next_area -> panel::paint ... -> light_on -> wait
/// ```
pub struct Ui {
    model: Model,
    screen: u8,
    view: View,
    page: u8,
    finger: Option<Finger>,
    /// The finger that touched the dark screen may still be down, though a
    /// cancelled report made us forget it.
    waking: bool,
    /// The model the panel was last drawn from, as far as touches care.
    drawn: Seen,
    /// When the backlight came on; `None` while it is off.
    lit_at: Option<u64>,
    /// `Pair` was sent from the list, which may not show pairing yet.
    asked_to_pair: bool,
    opened_at: u64,
    peek_until: u64,
    halves: [HalfWatch; 2],
    /// The warning last drawn, and when it changed.
    shown_alert: Option<Alert>,
    alert_at: u64,
    flash: (u64, u64),
    presses: [u8; WPM_SLOTS],
    press_slot: u64,
    last_layer: u8,
    layer_at: u64,
    host_at: u64,
    link_at: u64,
    touch_at: u64,
    active_at: u64,
    /// Backlight in percent, and minutes idle before it turns off (0: never).
    brightness: u8,
    off_after_min: u8,
    commands: heapless::Deque<Command, 8>,
    scene: Scene,
    shown: Shown,
}

impl Default for Ui {
    fn default() -> Self {
        Self::new()
    }
}

impl Ui {
    /// A screen showing an empty keyboard, with everything to be painted.
    pub fn new() -> Self {
        let mut shown = Shown::new();
        shown.invalidate();
        Self {
            model: Model::default(),
            screen: 0,
            view: View::Home,
            page: 0,
            finger: None,
            waking: false,
            drawn: Seen::of(&Model::default()),
            lit_at: None,
            asked_to_pair: false,
            opened_at: 0,
            peek_until: 0,
            halves: [HalfWatch::default(); 2],
            shown_alert: None,
            alert_at: 0,
            flash: (0, 0),
            presses: [0; WPM_SLOTS],
            press_slot: 0,
            last_layer: 0,
            // Far enough back that nothing animates at boot.
            layer_at: 0,
            host_at: 0,
            link_at: 0,
            touch_at: 0,
            active_at: 0,
            brightness: 80,
            off_after_min: 10,
            commands: heapless::Deque::new(),
            scene: Scene::new(),
            shown,
        }
    }

    /// Picks the design by index into [`SCREENS`]; out of range means 0.
    pub fn set_screen(&mut self, screen: u8) {
        let screen = if usize::from(screen) < SCREENS.len() {
            screen
        } else {
            0
        };
        if screen != self.screen {
            self.screen = screen;
            self.page = 0;
        }
    }

    /// The design in use, as an index into [`SCREENS`].
    pub fn screen(&self) -> u8 {
        self.screen
    }

    /// Backlight in percent, and how many idle minutes until it turns off;
    /// 0 keeps it on.
    pub fn set_backlight(&mut self, percent: u8, off_after_min: u8) {
        self.brightness = percent.min(100);
        self.off_after_min = off_after_min;
    }

    /// Takes in what the keyboard is doing now.
    pub fn set_model(&mut self, model: &Model, now: u64) {
        self.set_status(&model.status(), now);
        self.set_names(&model.names());
    }

    /// Takes in what the keyboard is doing now, all but the names.
    pub fn set_status(&mut self, model: &Status, now: u64) {
        let old = &self.model;
        let pressed = model.keys & !old.keys;
        if pressed != 0 {
            self.flash = (
                if now < self.flash.1 { self.flash.0 } else { 0 } | pressed,
                now + KEY_MS,
            );
            self.count_presses(pressed.count_ones() as u8, now);
        }
        let old = &self.model;
        if model.layer != old.layer {
            self.last_layer = old.layer;
            self.layer_at = now;
        }
        if model.host != old.host {
            self.host_at = now;
        }
        if model.host != old.host || (model.links.iter().zip(&old.hosts)).any(|(a, b)| *a != b.link)
        {
            self.link_at = now;
        }
        if model.keys != old.keys
            || model.layer != old.layer
            || model.host != old.host
            || model.suspended != old.suspended
        {
            self.active_at = now;
        }
        for (watch, half) in self.halves.iter_mut().zip(model.halves) {
            watch.update(half, now);
        }
        self.model.set_status(model);
    }

    /// Takes in the names of layers and computers.
    pub fn set_names(&mut self, names: &Names) {
        self.model.set_names(names);
    }

    fn count_presses(&mut self, n: u8, now: u64) {
        self.age_presses(now);
        let slot = &mut self.presses[(self.press_slot % WPM_SLOTS as u64) as usize];
        *slot = slot.saturating_add(n);
    }

    fn age_presses(&mut self, now: u64) {
        let slot = now / 500;
        for s in (self.press_slot + 1..=slot).take(WPM_SLOTS) {
            self.presses[(s % WPM_SLOTS as u64) as usize] = 0;
        }
        self.press_slot = slot;
    }

    /// Forget a contact after an input error. Unlike a lift this cannot
    /// commit a tap or swipe, and a missing report cannot become a hold. A
    /// finger that woke the screen stays spent until a real lift.
    pub fn cancel_touch(&mut self) {
        self.finger = None;
    }

    /// Takes in the finger's position, or `None` once it is lifted. Call it
    /// for every report of the touch chip.
    pub fn touch(&mut self, at: Option<(i16, i16)>, now: u64) {
        // The glass may still have been black when the finger landed.
        let dark = self.lit_at.is_none_or(|t| now < t);
        self.active_at = now;
        let Some(at) = at else {
            self.waking = false;
            if let Some(f) = self.finger.take() {
                self.lift(&f, now);
            }
            if self.view == View::Switcher {
                self.opened_at = now;
            }
            return;
        };
        if self.finger.is_none() {
            // Someone at the dongle can bring a missing half back, and its
            // own keys cannot.
            let missing =
                (self.model.halves.iter()).any(|h| matches!(h, Half::Lost | Half::Searching));
            if dark || missing {
                self.send(Command::Wake);
            }
            self.waking |= dark;
            self.touch_at = now;
            self.finger = Some(Finger {
                start: at,
                now: at,
                at: now,
                target: self.scene.hit(at.0, at.1),
                seen: self.drawn,
                seen_alert: self.shown_alert,
                sideways: None,
                spent: self.waking,
            });
        }
        if let Some(f) = &mut self.finger {
            f.now = at;
            let (dx, dy) = ((at.0 - f.start.0).abs(), (at.1 - f.start.1).abs());
            if f.sideways.is_none() && dx.max(dy) >= SWIPE_START && !f.spent {
                f.sideways = Some(dx > dy);
            }
        }
        self.check_hold(now);
    }

    /// When holding still on `target` does something, and how soon.
    fn hold(&self, seen: &Seen, target: Option<Target>) -> Option<(u64, Command)> {
        match (self.view, target?) {
            (View::Home, Target::Layer | Target::Lock(_)) => Some((HOLD_MS, Command::LockLayer(0))),
            (View::Home, Target::Hosts) if SCREENS.len() > 1 => Some((
                HOLD_SCREEN_MS,
                Command::SaveScreen((self.screen + 1) % SCREENS.len() as u8),
            )),
            // A new computer may pair in the place of one already there.
            (View::Switcher, Target::Host(h))
                if h != 0
                    && seen.link(h).is_some_and(|link| {
                        !matches!(link, HostLink::Empty | HostLink::Pairing)
                    }) =>
            {
                Some((HOLD_SCREEN_MS, Command::Pair(h)))
            }
            _ => None,
        }
    }

    fn hold_due(&self) -> Option<(u64, Command)> {
        let f = self
            .finger
            .as_ref()
            .filter(|f| !f.spent && f.sideways.is_none())?;
        self.hold(&f.seen, f.target).map(|(ms, c)| (f.at + ms, c))
    }

    fn check_hold(&mut self, now: u64) {
        let Some((_, command)) = self.hold_due().filter(|(due, _)| now >= *due) else {
            return;
        };
        let Some(f) = &mut self.finger else {
            return;
        };
        f.spent = true;
        let target = f.target;
        // If its meaning changed, the hold does nothing.
        if self.hold(&Seen::of(&self.model), target).map(|(_, c)| c) != Some(command) {
            return;
        }
        if let Command::SaveScreen(n) = command {
            self.set_screen(n);
        }
        self.send(command);
    }

    fn send(&mut self, command: Command) {
        if let Command::Pair(_) = command {
            self.asked_to_pair = true;
        }
        if self.commands.is_full() {
            self.commands.pop_front();
        }
        let _ = self.commands.push_back(command);
    }

    /// The next thing for the firmware to do.
    pub fn next_command(&mut self) -> Option<Command> {
        self.commands.pop_front()
    }

    fn drag(&self) -> Option<Drag> {
        let f = self.finger.as_ref().filter(|f| !f.spent)?;
        let by = if f.sideways? {
            f.now.0 - f.start.0
        } else {
            f.now.1 - f.start.1
        };
        let dir = match (f.sideways?, by < 0) {
            (true, true) => Dir::Left,
            (true, false) => Dir::Right,
            (false, true) => Dir::Up,
            (false, false) => Dir::Down,
        };
        let host = match dir {
            _ if self.view != View::Home => None,
            Dir::Left => Some(self.model.neighbour(1)),
            Dir::Right => Some(self.model.neighbour(-1)),
            _ => None,
        }
        .filter(|h| *h != self.model.host);
        Some(Drag {
            dir,
            by,
            armed: by.abs() >= SWIPE_COMMIT,
            host,
        })
    }

    fn lift(&mut self, f: &Finger, now: u64) {
        if f.spent {
            return;
        }
        let (then, is) = if let Some(sideways) = f.sideways {
            // `drag` reads the finger that was just taken out.
            let by = if sideways {
                f.now.0 - f.start.0
            } else {
                f.now.1 - f.start.1
            };
            if by.abs() < SWIPE_COMMIT {
                return;
            }
            (
                self.swipe(&f.seen, sideways, by < 0),
                self.swipe(&Seen::of(&self.model), sideways, by < 0),
            )
        } else if f.target.is_some() && self.scene.hit(f.now.0, f.now.1) == f.target {
            (
                self.tap(&f.seen, f.seen_alert, f.target),
                self.tap(&Seen::of(&self.model), self.alert(now), f.target),
            )
        } else {
            return;
        };
        if then == is {
            self.act(is);
        } else if then == Act::Send(Command::StopPairing) {
            // A cancel stays a cancel; the firmware ignores a needless one.
            self.send(Command::StopPairing);
        }
    }

    fn act(&mut self, act: Act) {
        match act {
            Act::Open => self.open(),
            Act::Close => self.close(),
            Act::Peek => self.peek_until = self.active_at + PEEK_MS,
            Act::Page(p) => self.page = p,
            Act::Send(c) => self.send(c),
            Act::Choose(host) => {
                if let Some(h) = host {
                    self.send(Command::SelectHost(h));
                }
                self.close();
            }
            Act::Dismiss(_) => self.dismiss(),
            Act::Nothing => {}
        }
    }

    fn close(&mut self) {
        self.view = View::Home;
        self.page = 0;
        // Leaving the switcher ends an unfinished pairing, even one the
        // model does not show yet.
        if self.pairing() || self.asked_to_pair {
            self.send(Command::StopPairing);
        }
        self.asked_to_pair = false;
    }

    fn pairing(&self) -> bool {
        self.model.hosts.iter().any(|h| h.link == HostLink::Pairing)
    }

    fn open(&mut self) {
        self.view = View::Switcher;
        self.page = 0;
        self.peek_until = 0;
        self.opened_at = self.active_at;
    }

    fn pages(&self) -> u8 {
        SCREENS[usize::from(self.screen)].switcher_pages()
    }

    /// What a swipe does, seeing `seen`.
    fn swipe(&self, seen: &Seen, sideways: bool, back: bool) -> Act {
        match (self.view, sideways, back) {
            (View::Home, true, _) => {
                let host = neighbour(&seen.links, seen.host, if back { 1 } else { -1 });
                if host == seen.host {
                    Act::Nothing
                } else {
                    Act::Send(Command::SelectHost(host))
                }
            }
            (View::Home, false, true) => Act::Open,
            (View::Home, false, false) => Act::Peek,
            (View::Switcher, true, true) => {
                Act::Page((self.page + 1).min(self.pages().saturating_sub(1)))
            }
            (View::Switcher, true, false) if self.page > 0 => Act::Page(self.page - 1),
            (View::Switcher, false, true) => Act::Nothing,
            (View::Switcher, _, false) => Act::Close,
        }
    }

    /// What a tap on `target` does, seeing `model` and `alert`.
    fn tap(&self, model: &Seen, alert: Option<Alert>, target: Option<Target>) -> Act {
        let Some(target) = target else {
            return Act::Nothing;
        };
        match target {
            Target::Hosts => Act::Open,
            Target::Home => Act::Close,
            Target::Page(p) => Act::Page(p.min(self.pages().saturating_sub(1))),
            Target::Layer => Act::Send(Command::LockLayer(
                (model.locked + 1) % model.layer_count.clamp(1, LAYERS as u8),
            )),
            Target::Lock(n) => Act::Send(Command::LockLayer(if n == model.locked { 0 } else { n })),
            Target::Host(h) => match model.link(h) {
                None => Act::Nothing,
                Some(HostLink::Empty) if h != 0 => Act::Send(Command::Pair(h)),
                Some(HostLink::Pairing) => Act::Send(Command::StopPairing),
                Some(_) => Act::Choose((h != model.host).then_some(h)),
            },
            Target::Alert => Act::Dismiss(topic(alert)),
            Target::Send(c) => Act::Send(c),
        }
    }

    /// The warning to show: a lost half first, then a low battery.
    fn alert(&self, now: u64) -> Option<Alert> {
        let sides = [Side::Left, Side::Right];
        if self.halves.iter().all(|w| w.lost(now)) {
            return Some(Alert {
                side: Side::Left,
                kind: AlertKind::BothLost,
            });
        }
        let lost = sides
            .into_iter()
            .find(|s| self.halves[*s as usize].lost(now));
        let lost = lost.map(|side| Alert {
            side,
            kind: AlertKind::Lost,
        });
        lost.or_else(|| {
            sides.into_iter().find_map(|side| {
                let p = self.halves[side as usize].low()?;
                (self.model.halves[side as usize] != Half::Lost).then_some(Alert {
                    side,
                    kind: AlertKind::Low(p),
                })
            })
        })
    }

    /// Hides the warning on show until its problem ends.
    fn dismiss(&mut self) {
        let Some(a) = self.alert(self.active_at) else {
            return;
        };
        let watch = &mut self.halves[a.side as usize];
        match a.kind {
            AlertKind::Low(_) => watch.low_dismissed = true,
            AlertKind::Lost => watch.lost_dismissed = true,
            AlertKind::BothLost => {
                for w in &mut self.halves {
                    w.lost_dismissed = true;
                }
            }
        }
    }

    /// Call once the panel shows a frame with the backlight on. A touch
    /// that began before the first such call only wakes the screen.
    pub fn light_on(&mut self, now: u64) {
        self.lit_at.get_or_insert(now);
    }

    /// Backlight in percent. It is off while the computer sleeps, while
    /// nothing has happened for a while, and never during a touch.
    pub fn backlight(&self, now: u64) -> u8 {
        let idle = now.saturating_sub(self.active_at);
        let off = self.off_after_min != 0 && idle >= u64::from(self.off_after_min) * 60_000;
        if self.finger.is_none() && (off || (self.model.suspended && idle >= 10_000)) {
            0
        } else {
            self.brightness
        }
    }

    /// Runs timers, draws the scene again and works out what changed.
    /// Returns when to call it next if nothing else happens.
    pub fn refresh(&mut self, now: u64) -> Option<u64> {
        self.check_hold(now);
        // Pairing takes a while on the computer's side, so wait for it.
        if self.pairing() {
            self.opened_at = now;
        }
        if self.view == View::Switcher
            && self.finger.is_none()
            && now >= self.opened_at + SWITCHER_MS
        {
            self.close();
        }
        let alert = self.alert(now);
        if topic(alert) != topic(self.shown_alert) {
            self.alert_at = now;
            if alert.is_some() {
                self.active_at = now;
            }
        }
        self.shown_alert = alert;
        if self.backlight(now) == 0 {
            self.lit_at = None;
            // Nobody can see it: no redraws until something happens, or a
            // lost half is due a warning.
            let due = self.halves.iter().filter(|w| !w.lost_dismissed);
            return due
                .filter_map(|w| w.lost_at)
                .map(|t| t + LOST_MS)
                .filter(|t| *t > now)
                .min();
        }
        self.age_presses(now);
        let typed: u32 = self.presses.iter().map(|n| u32::from(*n)).sum();
        let peek = now < self.peek_until;
        let cx = Cx {
            model: &self.model,
            view: self.view,
            page: self.page,
            pressed: self
                .finger
                .as_ref()
                .filter(|f| !f.spent && f.sideways.is_none())
                .and_then(|f| f.target),
            finger: self.finger.as_ref().map(|f| f.now),
            drag: self.drag(),
            peek,
            alert,
            keys: self.model.keys | if now < self.flash.1 { self.flash.0 } else { 0 },
            // Five keys to a word, over five seconds; a stray key is not typing.
            wpm: if typed < 3 {
                0
            } else {
                (typed * 12 / 5).min(250) as u8
            },
            last_layer: self.last_layer,
            layer_age: since(now, self.layer_at),
            host_age: since(now, self.host_at),
            touch_age: since(now, self.touch_at),
            link_age: since(now, self.link_at),
            alert_age: since(now, self.alert_at),
            now,
            wake: Cell::new(u64::MAX),
            wpm_read: Cell::new(false),
        };
        self.scene.clear();
        SCREENS[usize::from(self.screen)].draw(&cx, &mut self.scene);
        self.drawn = Seen::of(&self.model);
        let mut wake = cx.wake.get();
        // Speed falls as presses age, but only screens that show it care.
        // Pairing keeps the frames: each one pushes the switcher's timeout.
        let wpm_wake = cx.wpm_read.get() || self.pairing();
        self.shown.update(&self.scene);

        let mut at = |t: u64| {
            if t > now {
                wake = wake.min(t);
            }
        };
        at(self.flash.1);
        at(self.peek_until);
        if typed != 0 && wpm_wake {
            at((now / 500 + 1) * 500);
        }
        if self.view == View::Switcher && !self.pairing() {
            at(self.opened_at + SWITCHER_MS);
        }
        if let Some((due, _)) = self.hold_due() {
            at(due);
        }
        for w in &self.halves {
            if let Some(t) = w.lost_at {
                at(t + LOST_MS);
            }
        }
        if self.off_after_min != 0 {
            at(self.active_at + u64::from(self.off_after_min) * 60_000);
        }
        if self.model.suspended {
            at(self.active_at + 10_000);
        }
        (wake != u64::MAX).then_some(wake)
    }

    /// Forgets what the panel shows, so all of it is painted again.
    pub fn invalidate(&mut self) {
        self.shown.invalidate();
    }

    /// Takes the next rectangle to paint, leftmost first and at most `pixels`
    /// large, which must hold a full column. Paint it with [`crate::panel::paint`].
    pub fn next_area(&mut self, pixels: usize) -> Option<Rect> {
        self.shown.take(pixels)
    }

    /// All that [`Self::next_area`] will return for the frame as it is now.
    pub fn pieces(&self, pixels: usize) -> impl Iterator<Item = Rect> + Clone + use<> {
        self.shown.pieces(pixels)
    }

    /// Whether the panel is up to date.
    pub fn is_clean(&self) -> bool {
        self.shown.is_clean()
    }

    /// Paints one row of `area` into `out`, `area.w` pixels long.
    pub fn paint_row(&self, area: Rect, y: i16, out: &mut [Color]) {
        let picked = self.scene.pick(Rect { y, h: 1, ..area });
        self.scene.row(&picked, area.x, y, out);
    }

    /// The scene as last drawn, for tests and tools.
    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    /// The keyboard as last reported.
    pub fn model(&self) -> &Model {
        &self.model
    }

    /// The view that is open.
    pub fn view(&self) -> View {
        self.view
    }
}

/// Age of an event, or "long ago" for one that never happened.
fn since(now: u64, at: u64) -> u64 {
    if at == 0 {
        u64::MAX / 2
    } else {
        now.saturating_sub(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cx(model: &Model, now: u64) -> Cx<'_> {
        Cx {
            model,
            view: View::Home,
            page: 0,
            pressed: None,
            finger: None,
            drag: None,
            peek: false,
            alert: None,
            keys: 0,
            wpm: 0,
            last_layer: 0,
            layer_age: 0,
            host_age: 0,
            touch_age: 0,
            link_age: 0,
            alert_age: 0,
            now,
            wake: Cell::new(u64::MAX),
            wpm_read: Cell::new(false),
        }
    }

    #[test]
    fn status_and_names_make_the_whole_model() {
        fn name<const N: usize>(s: &str) -> heapless::String<N> {
            s.try_into().unwrap()
        }
        let model = Model {
            layer: 2,
            locked: 3,
            layer_count: 5,
            layer_names: core::array::from_fn(|i| name(["a", "b", "c", "d", "e", "", "g", "h"][i])),
            hosts: core::array::from_fn(|i| crate::Host {
                name: name(["", "Mac", "Pad", "Phone", "TV"][i]),
                link: [
                    HostLink::Away,
                    HostLink::Connecting,
                    HostLink::Pairing,
                    HostLink::Empty,
                    HostLink::Ready,
                ][i],
            }),
            host: 4,
            halves: [Half::Linked(Some(7)), Half::Asleep],
            keys: 1 << 40 | 9,
            mods: crate::Mods {
                ctrl: true,
                shift: false,
                alt: true,
                gui: true,
            },
            suspended: true,
        };
        let mut ui = Ui::new();
        ui.set_status(&model.status(), 5);
        assert_ne!(*ui.model(), model);
        ui.set_names(&model.names());
        assert_eq!(*ui.model(), model);
        // Names stay when only the status changes.
        ui.set_status(&Status::default(), 6);
        assert_eq!(ui.model().names(), model.names());
        assert_eq!(ui.model().status(), Status::default());
    }

    #[test]
    fn zero_periods_neither_divide_by_zero_nor_wake() {
        let model = Model::default();
        let cx = cx(&model, 1_234);
        assert!(!cx.blink(0));
        assert!(!cx.pulse(0, 10));
        assert!(!cx.pulse(100, 0));
        assert_eq!(cx.wake.get(), u64::MAX);
    }

    #[test]
    fn a_fresh_state_asks_for_the_frame_where_it_stops() {
        let model = Model::default();
        let soon = cx(&model, 10_000);
        assert!(soon.fresh(FRESH_MS - 500));
        assert_eq!(soon.wake.get(), 10_500);
        let later = cx(&model, 10_000);
        assert!(!later.fresh(FRESH_MS));
        assert_eq!(later.wake.get(), u64::MAX);
    }
}
