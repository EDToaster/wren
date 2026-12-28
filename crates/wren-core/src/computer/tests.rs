//! Sequences of switches, pairings and split dropouts, played through the
//! coordinator's use of [`KeyTarget`] and [`KeymapEngine`], down to what
//! each computer receives.

use std::vec::Vec;

use wren_protocol::{
    KeyCode, Modifiers, OutputMode, SplitKeyEdge, key_batches, pressed_bit, reconcile_key_batch,
};

use super::*;
use crate::{CorneMatrixMap as Map, DynamicConfig, EngineOutputs, SplitHalf};

const CTRL: u8 = 24;
const C: u8 = 27;
const W: u8 = 2;

/// Where reports go: the USB host or a Bluetooth profile.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Port {
    Usb,
    Bt(u8),
}

/// The coordinator, the split links of both halves and the computers.
struct Desk {
    engine: KeymapEngine,
    target: KeyTarget,
    config: DynamicConfig,
    mode: OutputMode,
    usb: bool,
    /// Whether the active profile's computer is connected.
    ble: bool,
    profile: u8,
    /// Keys each half physically holds, as a `pressed_mask`.
    physical: [u32; 2],
    /// Per half, what its link has handed on (`held` in the central's
    /// receive loop), or `None` while the half is away.
    linked: [Option<u32>; 2],
    /// Every report each port was sent, oldest first.
    sent: Vec<(Port, HidReport)>,
    now: u64,
}

impl Desk {
    /// A dongle, typing to Bluetooth profile 0 with both halves linked.
    fn dongle() -> Self {
        Self::new(OutputMode::Ble, false, true)
    }

    fn new(mode: OutputMode, usb: bool, ble: bool) -> Self {
        let mut desk = Self {
            engine: KeymapEngine::new(),
            target: KeyTarget::new(),
            config: DynamicConfig::corne_default(),
            mode,
            usb,
            ble,
            profile: 0,
            physical: [0; 2],
            linked: [Some(0); 2],
            sent: Vec::new(),
            now: 0,
        };
        desk.change(|_| {});
        desk
    }

    /// Where reports go, if anywhere.
    fn port(&self) -> Option<Port> {
        let chosen = self
            .target
            .chosen(self.mode, self.usb, self.ble, self.profile);
        chosen.map(|c| match c {
            Computer::Usb => Port::Usb,
            Computer::Bluetooth { profile, .. } => Port::Bt(profile),
        })
    }

    fn send(&mut self, port: Option<Port>, report: HidReport) {
        if let Some(port) = port {
            self.sent.push((port, report));
        }
    }

    /// Makes a change, then does what the coordinator's `sync_route` does:
    /// the computer left gets the keys let go, and the one chosen gets what
    /// is held now.
    fn change(&mut self, f: impl FnOnce(&mut Self)) {
        let from = self.port();
        f(self);
        let left = self.target.follow(
            &mut self.engine,
            self.mode,
            self.usb,
            self.ble,
            self.profile,
        );
        if let Some(report) = left {
            self.send(from, report);
        }
        let to = self.port();
        if to != from {
            self.send(to, self.engine.current_report());
        }
    }

    fn deliver(&mut self, out: EngineOutputs) {
        let port = self.port();
        for report in out.reports {
            self.send(port, report);
        }
    }

    fn select(&mut self, mode: OutputMode, profile: u8) {
        self.change(|desk| (desk.mode, desk.profile) = (mode, profile));
    }

    fn set_usb(&mut self, usb: bool) {
        self.change(|desk| desk.usb = usb);
    }

    /// The active profile's computer connects or goes away.
    fn set_ble(&mut self, ble: bool) {
        self.change(|desk| desk.ble = ble);
    }

    /// The screen's `Pair` on `profile`, or a host link reporting a fresh
    /// bond there.
    fn replace(&mut self, profile: u8) {
        self.change(|desk| desk.target.replace(profile));
    }

    fn side(half: SplitHalf) -> usize {
        match half {
            SplitHalf::Left => 0,
            SplitHalf::Right => 1,
        }
    }

    /// The half holding `key` presses or lets go of it and, if linked,
    /// sends that edge.
    fn key(&mut self, key: u8, pressed: bool) {
        let (half, row, col) = Map::matrix_position(key).unwrap();
        let i = Self::side(half);
        if pressed {
            self.physical[i] |= pressed_bit(row, col);
        } else {
            self.physical[i] &= !pressed_bit(row, col);
        }
        self.batch(half, &[SplitKeyEdge::new(row, col, pressed)]);
    }

    /// One batch from `half`, as the central's receive loop and the
    /// coordinator's `keys` handle it.
    fn batch(&mut self, half: SplitHalf, edges: &[SplitKeyEdge]) {
        let i = Self::side(half);
        let mask = self.physical[i];
        let Some(held) = self.linked[i].as_mut() else {
            return;
        };
        let out = reconcile_key_batch(held, false, mask, edges);
        for chunk in key_batches(&out) {
            for edge in chunk {
                let key = Map::key_index(half, edge.row(), edge.col()).unwrap();
                self.now += 10;
                let out = self
                    .engine
                    .handle_key_event(key, edge.pressed(), self.now, &self.config);
                self.deliver(out);
            }
            self.engine
                .keys_up(Map::half_mask(half) & !Map::held_keys(half, mask));
        }
    }

    /// The link to `half` drops: the coordinator lets go of its keys.
    fn drop_half(&mut self, half: SplitHalf) {
        self.linked[Self::side(half)] = None;
        let held = self.engine.pressed_keys() & Map::half_mask(half);
        for key in (0..Map::KEY_COUNT).filter(|k| held >> k & 1 == 1) {
            self.now += 10;
            let out = self.engine.drop_key(key, self.now, &self.config);
            self.deliver(out);
        }
    }

    /// `half` links again and sends what it holds.
    fn return_half(&mut self, half: SplitHalf) {
        self.linked[Self::side(half)] = Some(0);
        self.batch(half, &[]);
    }

    /// The last report `port` was sent.
    fn last(&self, port: Port) -> HidReport {
        self.sent
            .iter()
            .rev()
            .find(|(p, _)| *p == port)
            .map_or(HidReport::EMPTY, |(_, r)| *r)
    }

    /// Whether `port` was ever sent Ctrl, from report `since` on.
    fn got_ctrl(&self, port: Port, since: usize) -> bool {
        self.sent[since..]
            .iter()
            .any(|(p, r)| *p == port && ctrl(r))
    }
}

fn ctrl(report: &HidReport) -> bool {
    report.modifiers & Modifiers::LCTRL.bits() != 0
}

fn has(report: &HidReport, code: KeyCode) -> bool {
    report.keys.iter().any(|&k| u16::from(k) == code.0)
}

// ---------------------------------------------------------------------
// A split half drops out
// ---------------------------------------------------------------------

#[test]
fn a_key_held_through_a_dropout_stays_held_on_the_same_computer() {
    let mut desk = Desk::dongle();
    desk.key(CTRL, true);
    desk.drop_half(SplitHalf::Left);
    assert!(!ctrl(&desk.last(Port::Bt(0))));
    desk.return_half(SplitHalf::Left);
    assert!(ctrl(&desk.last(Port::Bt(0))), "Ctrl is held again");
    desk.key(C, true);
    assert!(has(&desk.last(Port::Bt(0)), KeyCode::C));
    assert!(ctrl(&desk.last(Port::Bt(0))));
}

#[test]
fn a_key_let_go_while_its_half_was_away_works_on_the_new_computer() {
    let mut desk = Desk::dongle();
    desk.key(CTRL, true);
    desk.select(OutputMode::Ble, 1);
    assert!(!ctrl(&desk.last(Port::Bt(0))));
    desk.drop_half(SplitHalf::Left);
    // Let go while the link is down: the half comes back holding nothing.
    desk.physical[0] = 0;
    desk.return_half(SplitHalf::Left);
    desk.key(CTRL, true);
    assert!(ctrl(&desk.last(Port::Bt(1))), "the first press counts");
}

#[test]
fn a_key_held_through_a_dropout_and_a_switch_stays_off_the_new_computer() {
    let mut desk = Desk::dongle();
    desk.key(CTRL, true);
    desk.drop_half(SplitHalf::Left);
    let since = desk.sent.len();
    desk.select(OutputMode::Ble, 1);
    desk.return_half(SplitHalf::Left);
    assert!(!desk.got_ctrl(Port::Bt(1), since), "Ctrl was for profile 0");
    desk.key(C, true);
    assert!(!desk.got_ctrl(Port::Bt(1), since));
    // Once let go, it is taken again.
    desk.key(C, false);
    desk.key(CTRL, false);
    desk.key(CTRL, true);
    assert!(ctrl(&desk.last(Port::Bt(1))));
}

#[test]
fn a_key_held_through_a_dropout_and_a_switch_back_stays_let_go() {
    let mut desk = Desk::dongle();
    desk.key(CTRL, true);
    desk.drop_half(SplitHalf::Left);
    desk.select(OutputMode::Ble, 1);
    desk.select(OutputMode::Ble, 0);
    let since = desk.sent.len();
    desk.return_half(SplitHalf::Left);
    assert!(!desk.got_ctrl(Port::Bt(0), since));
}

// ---------------------------------------------------------------------
// A computer is replaced on the same profile
// ---------------------------------------------------------------------

#[test]
fn replacing_a_computer_lets_go_of_the_keys_held_for_it() {
    let mut desk = Desk::dongle();
    desk.key(CTRL, true);
    // `Pair` on the profile in use.
    desk.replace(0);
    assert!(!ctrl(&desk.last(Port::Bt(0))), "the old computer is let go");
    // A key pressed while waiting is let go too once the new one pairs.
    desk.key(W, true);
    let since = desk.sent.len();
    desk.replace(0);
    assert_eq!(desk.engine.current_report(), HidReport::EMPTY);
    assert!(!desk.got_ctrl(Port::Bt(0), since));
    desk.key(W, false);
    desk.key(W, true);
    assert!(has(&desk.last(Port::Bt(0)), KeyCode::W));
}

#[test]
fn a_replacement_nobody_takes_leaves_the_old_computer_working() {
    let mut desk = Desk::dongle();
    desk.key(CTRL, true);
    desk.replace(0);
    desk.key(CTRL, false);
    desk.key(CTRL, true);
    desk.key(C, true);
    let report = desk.last(Port::Bt(0));
    assert!(ctrl(&report) && has(&report, KeyCode::C));
}

#[test]
fn replacing_another_profile_keeps_the_keys_held() {
    let mut desk = Desk::dongle();
    desk.key(CTRL, true);
    desk.replace(2);
    assert!(ctrl(&desk.last(Port::Bt(0))));
}

// ---------------------------------------------------------------------
// Output changes that do or do not change the computer
// ---------------------------------------------------------------------

#[test]
fn a_profile_switch_while_typing_over_usb_keeps_the_keys_held() {
    for mode in [OutputMode::Usb, OutputMode::Auto] {
        let mut desk = Desk::new(mode, true, true);
        desk.key(CTRL, true);
        desk.select(mode, 1);
        desk.key(C, true);
        let report = desk.last(Port::Usb);
        assert!(ctrl(&report) && has(&report, KeyCode::C), "{mode:?}");
    }
}

#[test]
fn auto_moving_between_usb_and_bluetooth_lets_go_of_the_keys() {
    let mut desk = Desk::new(OutputMode::Auto, true, true);
    desk.key(CTRL, true);
    desk.set_usb(false);
    assert!(!ctrl(&desk.last(Port::Usb)));
    assert!(!desk.got_ctrl(Port::Bt(0), 0));

    let mut desk = Desk::new(OutputMode::Auto, false, true);
    desk.key(CTRL, true);
    desk.set_usb(true);
    assert!(!ctrl(&desk.last(Port::Bt(0))));
    assert!(!desk.got_ctrl(Port::Usb, 0));
}

#[test]
fn usb_coming_or_going_in_a_fixed_mode_keeps_the_keys_held() {
    for (mode, port) in [(OutputMode::Usb, Port::Usb), (OutputMode::Ble, Port::Bt(0))] {
        let mut desk = Desk::new(mode, true, true);
        desk.key(CTRL, true);
        desk.set_usb(false);
        desk.set_usb(true);
        assert!(ctrl(&desk.last(port)), "{mode:?}");
    }
}

#[test]
fn a_switch_of_computer_lets_go_of_the_keys() {
    let mut desk = Desk::dongle();
    desk.key(CTRL, true);
    desk.select(OutputMode::Ble, 1);
    assert!(!ctrl(&desk.last(Port::Bt(0))));
    desk.select(OutputMode::Usb, 1);
    assert!(!desk.got_ctrl(Port::Bt(1), 0));
    assert!(!desk.got_ctrl(Port::Usb, 0));
}

#[test]
fn choosing_the_computer_already_chosen_keeps_the_keys() {
    let mut desk = Desk::dongle();
    desk.key(CTRL, true);
    desk.select(OutputMode::Ble, 0);
    assert!(ctrl(&desk.last(Port::Bt(0))));
}

// ---------------------------------------------------------------------
// Auto with no computer connected for a while
// ---------------------------------------------------------------------

#[test]
fn a_usb_reset_keeps_the_keys_held_for_the_same_computer() {
    let mut desk = Desk::new(OutputMode::Auto, true, false);
    desk.key(CTRL, true);
    desk.set_usb(false);
    desk.set_usb(true);
    assert!(ctrl(&desk.last(Port::Usb)), "Ctrl is held again");
    desk.key(C, true);
    let report = desk.last(Port::Usb);
    assert!(ctrl(&report) && has(&report, KeyCode::C));
}

#[test]
fn a_key_held_before_the_first_computer_connects_reaches_it() {
    let mut desk = Desk::new(OutputMode::Auto, false, false);
    desk.key(CTRL, true);
    desk.set_usb(true);
    desk.key(C, true);
    let report = desk.last(Port::Usb);
    assert!(ctrl(&report) && has(&report, KeyCode::C));
}

#[test]
fn after_usb_goes_bluetooth_gets_only_the_keys_pressed_since() {
    let mut desk = Desk::new(OutputMode::Auto, true, false);
    desk.key(CTRL, true);
    desk.set_usb(false);
    desk.key(W, true);
    desk.set_ble(true);
    assert!(
        has(&desk.last(Port::Bt(0)), KeyCode::W),
        "pressed in between"
    );
    desk.key(C, true);
    assert!(!desk.got_ctrl(Port::Bt(0), 0), "Ctrl was for USB");
}

#[test]
fn keys_let_go_while_usb_is_away_are_up_when_it_returns() {
    let mut desk = Desk::new(OutputMode::Auto, true, false);
    desk.key(CTRL, true);
    desk.key(C, true);
    desk.set_usb(false);
    desk.key(C, false);
    desk.set_usb(true);
    let report = desk.last(Port::Usb);
    assert!(ctrl(&report) && !has(&report, KeyCode::C));
    desk.key(CTRL, false);
    desk.set_usb(false);
    desk.set_usb(true);
    assert_eq!(desk.last(Port::Usb), HidReport::EMPTY);
}

#[test]
fn a_bluetooth_computer_that_returns_keeps_the_keys_held() {
    let mut desk = Desk::new(OutputMode::Auto, false, true);
    desk.key(CTRL, true);
    desk.set_ble(false);
    desk.set_ble(true);
    desk.key(C, true);
    let report = desk.last(Port::Bt(0));
    assert!(ctrl(&report) && has(&report, KeyCode::C));
}

#[test]
fn a_key_held_on_bluetooth_stays_off_usb_after_a_gap() {
    let mut desk = Desk::new(OutputMode::Auto, false, true);
    desk.key(CTRL, true);
    desk.set_ble(false);
    desk.key(W, true);
    desk.set_usb(true);
    assert!(has(&desk.last(Port::Usb), KeyCode::W));
    assert!(!desk.got_ctrl(Port::Usb, 0));
}

#[test]
fn a_key_pressed_again_in_a_gap_goes_to_the_next_computer() {
    let mut desk = Desk::new(OutputMode::Auto, true, false);
    desk.key(CTRL, true);
    desk.set_usb(false);
    desk.key(CTRL, false);
    desk.key(CTRL, true);
    desk.set_ble(true);
    assert!(ctrl(&desk.last(Port::Bt(0))));
}

#[test]
fn a_key_repeated_by_a_returning_half_in_a_gap_stays_off_the_next_computer() {
    let mut desk = Desk::new(OutputMode::Auto, true, false);
    desk.key(CTRL, true);
    desk.set_usb(false);
    desk.drop_half(SplitHalf::Left);
    desk.return_half(SplitHalf::Left);
    desk.set_ble(true);
    desk.key(C, true);
    assert!(!desk.got_ctrl(Port::Bt(0), 0));
}

#[test]
fn a_key_let_go_while_its_half_was_away_in_a_gap_goes_to_the_next_computer() {
    let mut desk = Desk::new(OutputMode::Auto, true, false);
    desk.key(CTRL, true);
    desk.set_usb(false);
    desk.drop_half(SplitHalf::Left);
    desk.physical[0] = 0;
    desk.return_half(SplitHalf::Left);
    desk.key(CTRL, true);
    desk.set_ble(true);
    assert!(ctrl(&desk.last(Port::Bt(0))));
}

#[test]
fn a_profile_switch_in_a_gap_on_bluetooth_lets_go_at_once() {
    let mut desk = Desk::new(OutputMode::Auto, false, true);
    desk.key(CTRL, true);
    desk.set_ble(false);
    desk.key(W, true);
    desk.select(OutputMode::Auto, 1);
    assert!(!ctrl(&desk.engine.current_report()));
    // Profile 1's computer connects: it gets what was pressed in the gap.
    desk.set_ble(true);
    let report = desk.last(Port::Bt(1));
    assert!(has(&report, KeyCode::W) && !ctrl(&report));
}

#[test]
fn a_profile_switch_in_a_gap_after_usb_keeps_the_keys_for_usb() {
    let mut desk = Desk::new(OutputMode::Auto, true, false);
    desk.key(CTRL, true);
    desk.set_usb(false);
    desk.select(OutputMode::Auto, 1);
    desk.set_usb(true);
    assert!(ctrl(&desk.last(Port::Usb)));

    let mut desk = Desk::new(OutputMode::Auto, true, false);
    desk.key(CTRL, true);
    desk.set_usb(false);
    desk.select(OutputMode::Auto, 1);
    desk.set_ble(true);
    desk.key(C, true);
    assert!(!desk.got_ctrl(Port::Bt(1), 0));
}

#[test]
fn a_pairing_given_up_lets_go_of_the_keys_pressed_while_waiting() {
    let mut desk = Desk::dongle();
    desk.replace(0);
    desk.key(CTRL, true);
    let since = desk.sent.len();
    // The window is stopped or times out, then the old computer returns.
    desk.replace(0);
    desk.key(C, true);
    assert!(!desk.got_ctrl(Port::Bt(0), since));
}
