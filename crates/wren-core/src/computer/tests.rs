//! Sequences of switches, pairings and split dropouts, played through the
//! coordinator's use of [`KeyTarget`] and [`KeymapEngine`], down to what
//! each computer receives.

use std::vec;
use std::vec::Vec;

use wren_protocol::{
    Action, ComboDef, ComboKeys, KeyCode, Modifiers, OutputMode, SplitKeyEdge, key_batches,
    pressed_bit, reconcile_key_batch,
};

use super::*;
use crate::{CorneMatrixMap as Map, DynamicConfig, EngineOutputs, SplitHalf};

const CTRL: u8 = 24;
const C: u8 = 27;
const W: u8 = 2;
const Q: u8 = 1;
const F: u8 = 16;
const Z: u8 = 25;
const X: u8 = 26;
const MO_NUM: u8 = 37;
const K: u8 = 20;
const L: u8 = 21;
const TAP_LAYER: u8 = 40;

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

    /// Whether `key` is physically held, linked or not.
    fn holds(&self, key: u8) -> bool {
        let (half, row, col) = Map::matrix_position(key).unwrap();
        self.physical[Self::side(half)] & pressed_bit(row, col) != 0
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

    /// Time passes and the engine's timers run.
    fn tick(&mut self, ms: u64) {
        self.now += ms;
        let out = self.engine.tick(self.now, &self.config);
        self.deliver(out);
    }

    fn combo(&mut self, id: u8, keys: &[u8], action: Action) {
        let combo = ComboDef {
            id,
            enabled: true,
            layer_mask: ComboDef::ALL_LAYERS,
            timeout_ms: 50,
            keys: ComboKeys::from_slice(keys).unwrap(),
            action,
        };
        self.config.set_combo(combo).unwrap();
    }

    /// Whether `port` was ever sent `code`.
    fn got(&self, port: Port, code: KeyCode) -> bool {
        self.sent.iter().any(|(p, r)| *p == port && has(r, code))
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
fn a_key_let_go_while_its_half_is_away_is_not_held_again_when_the_computer_returns() {
    let mut desk = Desk::new(OutputMode::Auto, true, false);
    desk.key(CTRL, true);
    desk.set_usb(false);
    desk.drop_half(SplitHalf::Left);
    desk.set_usb(true);
    desk.key(CTRL, false);
    desk.return_half(SplitHalf::Left);
    assert_eq!(desk.engine.current_report(), HidReport::EMPTY);
}

/// K and L together hold a layer. Their half drops after the computer went,
/// only L is let go, and K must not reach the computer that comes next.
#[test]
fn a_layer_combo_split_by_a_dropout_stays_off_the_next_computer() {
    let held = |usb| {
        let mut desk = Desk::new(OutputMode::Auto, usb, !usb);
        desk.combo(0, &[K, L], Action::MomentaryLayer(1));
        desk.key(K, true);
        desk.key(L, true);
        desk.tick(1_000);
        assert_ne!(desk.engine.active_layer_mask(), 1, "the combo fired");
        desk
    };
    let check = |mut desk: Desk, port, how: &str| {
        desk.tick(1_000);
        desk.key(K, false);
        desk.tick(1_000);
        let typed = |desk: &Desk| {
            let mut to = desk.sent.iter().filter(|(p, _)| *p == port);
            to.any(|(_, r)| *r != HidReport::EMPTY)
        };
        assert!(!typed(&desk), "{how}: a key held before reached it");
        assert_eq!(desk.engine.active_layer_mask(), 1, "{how}");
        desk.key(K, true);
        desk.tick(1_000);
        assert!(typed(&desk), "{how}: K works once pressed again");
    };

    for back_first in [false, true] {
        let mut desk = held(true);
        desk.set_usb(false);
        desk.drop_half(SplitHalf::Right);
        desk.key(L, false);
        if back_first {
            desk.return_half(SplitHalf::Right);
            desk.set_ble(true);
        } else {
            desk.set_ble(true);
            desk.return_half(SplitHalf::Right);
        }
        check(desk, Port::Bt(0), "after a gap");
    }

    let mut desk = held(false);
    desk.select(OutputMode::Ble, 1);
    desk.drop_half(SplitHalf::Right);
    desk.key(L, false);
    desk.return_half(SplitHalf::Right);
    check(desk, Port::Bt(1), "after a switch");
}

#[test]
fn a_profile_switch_in_a_gap_on_bluetooth_forgets_the_keys_held() {
    let mut desk = Desk::new(OutputMode::Auto, false, true);
    desk.key(CTRL, true);
    desk.set_ble(false);
    desk.key(W, true);
    desk.select(OutputMode::Auto, 1);
    // Profile 1's computer connects: it gets what was pressed in the gap.
    desk.set_ble(true);
    let report = desk.last(Port::Bt(1));
    assert!(has(&report, KeyCode::W) && !ctrl(&report));

    let mut desk = Desk::new(OutputMode::Auto, false, true);
    desk.key(CTRL, true);
    desk.set_ble(false);
    desk.select(OutputMode::Auto, 1);
    desk.select(OutputMode::Auto, 0);
    desk.set_ble(true);
    desk.key(C, true);
    assert!(!ctrl(&desk.last(Port::Bt(0))), "Ctrl stays let go");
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

#[test]
fn a_key_released_in_a_gap_behind_an_undecided_hold_tap_is_not_stuck() {
    let mut desk = Desk::new(OutputMode::Auto, true, false);
    desk.key(CTRL, true);
    desk.key(F, true);
    desk.set_usb(false);
    desk.key(CTRL, false);
    desk.set_ble(true);
    desk.key(F, false);
    desk.tick(1_000);
    assert_eq!(desk.engine.current_report(), HidReport::EMPTY);
    assert_eq!(desk.last(Port::Bt(0)), HidReport::EMPTY);
}

#[test]
fn a_layer_released_in_a_gap_behind_an_undecided_hold_tap_is_not_stuck() {
    let mut desk = Desk::new(OutputMode::Auto, true, false);
    desk.key(MO_NUM, true);
    desk.key(F, true);
    desk.set_usb(false);
    desk.key(MO_NUM, false);
    desk.set_ble(true);
    desk.key(F, false);
    desk.tick(1_000);
    assert_eq!(desk.engine.active_layer_mask(), 1);
}

#[test]
fn a_key_pressed_in_a_gap_behind_an_undecided_hold_tap_reaches_the_next_computer() {
    let mut desk = Desk::new(OutputMode::Auto, true, false);
    desk.key(F, true);
    desk.set_usb(false);
    desk.key(W, true);
    desk.set_ble(true);
    assert!(has(&desk.last(Port::Bt(0)), KeyCode::W));
}

#[test]
fn a_combo_pressed_in_a_gap_reaches_the_next_computer() {
    let mut desk = Desk::new(OutputMode::Auto, true, false);
    desk.combo(
        0,
        &[Q, W],
        Action::hold_tap(0, KeyCode::RALT, KeyCode::CAPS),
    );
    desk.set_usb(false);
    desk.key(Q, true);
    desk.key(W, true);
    desk.set_ble(true);
    desk.key(Q, false);
    desk.key(W, false);
    assert!(desk.got(Port::Bt(0), KeyCode::CAPS));
}

// ---------------------------------------------------------------------
// Random sequences
// ---------------------------------------------------------------------

/// xorshift64*, so that a failing seed can be replayed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// What a key can put in a report: keyboard usages and modifier bits.
#[derive(Clone, Default)]
struct Sends {
    usages: Vec<u16>,
    mods: u8,
}

impl Sends {
    fn add(&mut self, code: KeyCode, mods: Modifiers) {
        match code.modifier_mask() {
            Some(mask) => self.mods |= mask.bits(),
            None => self.usages.push(code.0),
        }
        self.mods |= mods.bits();
    }

    /// `None` for actions this test leaves out.
    fn of(action: Action) -> Option<Self> {
        let mut sends = Self::default();
        match action {
            Action::NoOp | Action::Transparent | Action::MomentaryLayer(_) => {}
            Action::Key { code, mods } if code.consumer_usage().is_none() => {
                sends.add(code, mods);
            }
            Action::HoldTap {
                hold_code,
                hold_mods,
                tap_code,
                tap_mods,
                ..
            } => {
                sends.add(hold_code, hold_mods);
                sends.add(tap_code, tap_mods);
            }
            Action::LayerTap {
                tap_code, tap_mods, ..
            } => sends.add(tap_code, tap_mods),
            _ => return None,
        }
        Some(sends)
    }

    fn meets(&self, other: &Self) -> bool {
        self.mods & other.mods != 0 || self.usages.iter().any(|u| other.usages.contains(u))
    }

    /// Whether all of `report` could come from these.
    fn covers(&self, report: &HidReport) -> bool {
        let overflow = (0..report.overflow.len() * 8)
            .filter(|&u| report.overflow[u / 8] >> (u % 8) & 1 == 1)
            .map(|u| u as u16);
        let usages = report
            .keys
            .iter()
            .filter(|&&k| k != 0)
            .map(|&k| u16::from(k));
        report.modifiers & !self.mods == 0
            && usages.chain(overflow).all(|u| self.usages.contains(&u))
    }

    fn in_report(&self, report: &HidReport) -> bool {
        report.modifiers & self.mods != 0
            || self.usages.iter().any(|&u| {
                report.keys.contains(&(u as u8))
                    || report
                        .overflow
                        .get(usize::from(u / 8))
                        .is_some_and(|b| b >> (u % 8) & 1 == 1)
            })
    }
}

/// Factory keys whose output no other of them shares, so that a report
/// shows which key it came from, with what each can send through any
/// layer or combo.
fn distinct_keys(config: &DynamicConfig) -> Vec<(u8, Sends)> {
    let mut chosen: Vec<(u8, Sends)> = Vec::new();
    'key: for key in 0..config.key_count {
        let mut sends = Sends::default();
        for layer in &config.layers {
            let Some(more) = Sends::of(layer[usize::from(key)]) else {
                continue 'key;
            };
            sends.usages.extend(more.usages);
            sends.mods |= more.mods;
        }
        if chosen.iter().all(|(_, other)| !sends.meets(other)) {
            chosen.push((key, sends));
        }
    }
    for combo in config.combos.iter().filter(|c| c.enabled) {
        let extra = Sends::of(combo.action).unwrap();
        assert!(chosen.iter().all(|(_, s)| !s.meets(&extra)));
        for &key in combo.keys.as_slice() {
            let (_, sends) = chosen.iter_mut().find(|(k, _)| *k == key).unwrap();
            sends.usages.extend(&extra.usages);
            sends.mods |= extra.mods;
        }
    }
    chosen
}

/// Random typing, ticks, split dropouts and computers coming, going and
/// being switched, in Auto between USB and two Bluetooth profiles.
fn random_sequence(seed: u64) {
    let mut rng = Rng(seed);
    let mut desk = Desk::new(OutputMode::Auto, rng.below(2) == 0, rng.below(2) == 0);
    desk.combo(
        0,
        &[Q, W],
        Action::hold_tap(0, KeyCode::RALT, KeyCode::CAPS),
    );
    desk.combo(1, &[Z, X], Action::key(KeyCode::INSERT));
    desk.combo(2, &[K, L], Action::MomentaryLayer(1));
    desk.config.layers[0][usize::from(TAP_LAYER)] = Action::layer_tap(0, 1, KeyCode(0x68));
    let keys = distinct_keys(&desk.config);
    // A few keys each, so that undecided keys and gaps often meet.
    let mut pool: Vec<u8> = keys.iter().map(|&(k, _)| k).collect();
    if rng.below(4) == 0 {
        // Keys that hold a layer, or type if taken for a new press.
        pool = vec![K, L, TAP_LAYER];
    } else {
        pool.retain(|_| rng.below(4) == 0);
    }
    if pool.is_empty() {
        pool.push(keys[0].0);
    }
    let mut ble = [desk.ble, rng.below(2) == 0];
    // Per key held: the computer it was first sent to, `None` while it has
    // not been sent anywhere yet.
    let mut owner: [Option<Option<Port>>; 64] = [None; 64];
    let mut trace = Vec::new();

    let mut checked = 0;
    for step in 0..400 {
        let roll = rng.below(100);
        let key = pool[rng.below(pool.len() as u64) as usize];
        let (half, ..) = Map::matrix_position(key).unwrap();
        let held = desk.holds(key);
        let linked = desk.linked[Desk::side(half)].is_some();
        let profile = rng.below(2) as u8;
        let event = match roll {
            0..45 => {
                desk.key(key, !held);
                owner[usize::from(key)] = match (held, linked) {
                    (false, true) => Some(desk.port()),
                    _ => None,
                };
                "key"
            }
            45..70 => {
                desk.tick(rng.below(300));
                "tick"
            }
            70..78 => {
                desk.set_usb(!desk.usb);
                "usb"
            }
            78..86 => {
                ble[usize::from(desk.profile)] ^= true;
                desk.set_ble(!desk.ble);
                "ble"
            }
            86..92 => {
                desk.change(|d| (d.profile, d.ble) = (profile, ble[usize::from(profile)]));
                "profile"
            }
            92..96 if linked => {
                desk.drop_half(half);
                "drop"
            }
            92..96 => {
                desk.return_half(half);
                for &(k, _) in &keys {
                    let (h, ..) = Map::matrix_position(k).unwrap();
                    if h == half && desk.holds(k) && owner[usize::from(k)].is_none() {
                        owner[usize::from(k)] = Some(desk.port());
                    }
                }
                "return"
            }
            _ => {
                desk.replace(profile);
                "replace"
            }
        };
        trace.push((event, key, desk.port()));
        if let Some(port) = desk.port() {
            for o in owner.iter_mut().filter(|o| **o == Some(None)) {
                *o = Some(Some(port));
            }
        }
        for &(port, report) in &desk.sent[checked..] {
            for &(k, ref sends) in &keys {
                let other = owner[usize::from(k)].flatten().is_some_and(|p| p != port);
                assert!(
                    !(other && sends.in_report(&report)),
                    "seed {seed} step {step}: key {k} held for {:?} reached {port:?}\n{trace:?}",
                    owner[usize::from(k)]
                );
            }
        }
        checked = desk.sent.len();
        // Once nothing waits on a timeout, all that is held must be held
        // physically.
        if desk.engine.next_deadline_ms().is_none() {
            let mut held = Sends::default();
            for (_, sends) in keys.iter().filter(|(k, _)| desk.holds(*k)) {
                held.usages.extend(&sends.usages);
                held.mods |= sends.mods;
            }
            let report = desk.engine.current_report();
            let layers = desk.engine.active_layer_mask();
            assert!(
                held.covers(&report) && (layers == 1 || keys.iter().any(|(k, _)| desk.holds(*k))),
                "seed {seed} step {step}: stuck {report:?} layers {layers}\n{trace:?}"
            );
        }
    }

    for half in [SplitHalf::Left, SplitHalf::Right] {
        if desk.linked[Desk::side(half)].is_none() {
            desk.return_half(half);
        }
    }
    for &(key, _) in &keys {
        if desk.holds(key) {
            desk.key(key, false);
        }
    }
    desk.tick(10_000);
    let stuck = |what: &str| std::format!("seed {seed}: {what}\n{trace:?}");
    assert_eq!(
        desk.engine.current_report(),
        HidReport::EMPTY,
        "{}",
        stuck("key stuck")
    );
    assert_eq!(
        desk.engine.active_layer_mask(),
        1,
        "{}",
        stuck("layer stuck")
    );
    if let Some(port) = desk.port() {
        assert_eq!(desk.last(port), HidReport::EMPTY, "{}", stuck("report"));
    }
}

#[test]
fn random_sequences_let_go_of_everything_and_keep_keys_to_their_computer() {
    // 4911 once restored a key that a released layer combo left behind.
    for seed in (1..=2_000).chain([4911]) {
        random_sequence(seed);
    }
}
