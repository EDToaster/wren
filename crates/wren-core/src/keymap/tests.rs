//! Behavior tests of the keymap engine, mostly on the factory Corne layout.

use std::vec::Vec;

use wren_protocol::{
    Action, ComboDef, ComboKeys, Component, HoldTapFlavor, HoldTapProfile, KeyCode, MAX_LAYERS,
    Modifiers,
};

use super::{EngineOutputs, HidReport, KeymapEngine, MAX_CAPTURED_EVENTS, SystemEvent};
use crate::config::DynamicConfig;

// Positions on the factory Corne layout.
const Q: u8 = 1;
const W: u8 = 2;
const E: u8 = 3;
const R: u8 = 4;
const T: u8 = 5;
const Y: u8 = 6;
const U: u8 = 7;
const I: u8 = 8;
const O: u8 = 9;
const LSHIFT: u8 = 12;
const A: u8 = 13;
const D: u8 = 15;
/// `&hml LEFT_GUI F`.
const F: u8 = 16;
const G: u8 = 17;
/// `&hmr LEFT_GUI J`.
const J: u8 = 19;
const K: u8 = 20;
/// `&mo 2` (num).
const MO_NUM: u8 = 37;
const SPACE: u8 = 38;
/// `&mo 1` (nav).
const MO_NAV: u8 = 40;

// Positions of nav layer keys.
const NAV_BT_SEL_0: u8 = 5;
const NAV_MINUS: u8 = 7;
const NAV_LEFT: u8 = 19;
/// `&kp LS(N9)`.
const NAV_LPAR: u8 = 31;
/// `&kp LS(N0)`.
const NAV_RPAR: u8 = 32;
const NAV_PLAY_PAUSE: u8 = 35;

const NONE: Modifiers = Modifiers::NONE;
const GUI: Modifiers = Modifiers::LGUI;
const SHIFT: Modifiers = Modifiers::LSHIFT;

/// A spare profile slot the tests are free to redefine.
const TEST_PROFILE: u8 = 2;

/// An engine together with its config.
struct Rig {
    engine: KeymapEngine,
    config: DynamicConfig,
}

impl Rig {
    fn corne() -> Self {
        Self {
            engine: KeymapEngine::new(),
            config: DynamicConfig::corne_default(),
        }
    }

    fn press(&mut self, key: u8, at_ms: u64) -> EngineOutputs {
        self.engine.handle_key_event(key, true, at_ms, &self.config)
    }

    fn release(&mut self, key: u8, at_ms: u64) -> EngineOutputs {
        self.engine
            .handle_key_event(key, false, at_ms, &self.config)
    }

    fn tick(&mut self, at_ms: u64) -> EngineOutputs {
        self.engine.tick(at_ms, &self.config)
    }

    fn deadline(&self) -> Option<u64> {
        self.engine.next_deadline_ms()
    }

    /// Presses `key` at `at_ms` and releases it 30 ms later; returns the
    /// reports of both steps.
    fn tap(&mut self, key: u8, at_ms: u64) -> Vec<HidReport> {
        let mut reports = self.press(key, at_ms).reports.to_vec();
        reports.extend(self.release(key, at_ms + 30).reports);
        reports
    }

    fn set_key(&mut self, layer: u8, key: u8, action: Action) {
        self.config.set_key(layer, key, action).unwrap();
    }

    /// Redefines [`TEST_PROFILE`].
    fn set_test_profile(&mut self, profile: HoldTapProfile) {
        self.config
            .set_hold_tap_profile(HoldTapProfile {
                id: TEST_PROFILE,
                ..profile
            })
            .unwrap();
    }

    fn set_combo(&mut self, id: u8, keys: &[u8], action: Action) {
        self.config
            .set_combo(ComboDef {
                id,
                enabled: true,
                layer_mask: ComboDef::ALL_LAYERS,
                timeout_ms: 50,
                keys: ComboKeys::from_slice(keys).unwrap(),
                action,
            })
            .unwrap();
    }
}

/// A keyboard report with `mods` and `keys` and no consumer usage.
fn kb(mods: Modifiers, keys: &[KeyCode]) -> HidReport {
    let mut report = HidReport {
        modifiers: mods.bits(),
        ..HidReport::EMPTY
    };
    assert!(keys.len() <= report.keys.len());
    for (slot, key) in report.keys.iter_mut().zip(keys) {
        *slot = key.hid_usage().expect("a keyboard page key");
    }
    report
}

/// A hold-tap profile with no timing rules besides the tapping term and no
/// positional rule.
fn plain_profile(flavor: HoldTapFlavor) -> HoldTapProfile {
    HoldTapProfile {
        id: TEST_PROFILE,
        flavor,
        tapping_term_ms: 200,
        quick_tap_ms: 0,
        require_prior_idle_ms: 0,
        hold_trigger_on_release: false,
        hold_trigger_mask: 0,
    }
}

/// Bit set of key positions.
fn mask(positions: &[u8]) -> u64 {
    positions.iter().fold(0, |mask, p| mask | 1 << p)
}

// ---------------------------------------------------------------------
// Plain keys, modifiers and chords
// ---------------------------------------------------------------------

#[test]
fn plain_key_press_and_release() {
    let mut rig = Rig::corne();

    let out = rig.press(Q, 0);
    assert_eq!(out.reports.as_slice(), [kb(NONE, &[KeyCode::Q])]);
    assert!(out.system_events.is_empty());
    assert_eq!(out.active_layer_mask, 1);
    assert_eq!(rig.engine.current_report(), kb(NONE, &[KeyCode::Q]));
    assert_eq!(rig.engine.pressed_keys(), 1 << Q);
    assert_eq!(rig.deadline(), None);

    let out = rig.release(Q, 40);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
    assert!(rig.engine.is_idle());
    assert_eq!(rig.deadline(), None);
}

#[test]
fn keys_are_reported_in_press_order() {
    let mut rig = Rig::corne();
    let _ = rig.press(W, 0);
    let _ = rig.press(Q, 10);
    let out = rig.press(E, 20);
    assert_eq!(
        out.reports.as_slice(),
        [kb(NONE, &[KeyCode::W, KeyCode::Q, KeyCode::E])]
    );

    let out = rig.release(W, 30);
    assert_eq!(
        out.reports.as_slice(),
        [kb(NONE, &[KeyCode::Q, KeyCode::E])]
    );
}

#[test]
fn modifier_key_applies_to_later_keys() {
    let mut rig = Rig::corne();

    let out = rig.press(LSHIFT, 0);
    assert_eq!(out.reports.as_slice(), [kb(SHIFT, &[])]);
    let out = rig.press(Q, 500);
    assert_eq!(out.reports.as_slice(), [kb(SHIFT, &[KeyCode::Q])]);
    let out = rig.release(LSHIFT, 550);
    assert_eq!(out.reports.as_slice(), [kb(NONE, &[KeyCode::Q])]);
    let out = rig.release(Q, 600);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
}

#[test]
fn chorded_key_sends_and_releases_its_modifier_with_the_key() {
    let mut rig = Rig::corne();
    let _ = rig.press(MO_NAV, 0);

    // `LS(N9)`: shift and 9 arrive in the same report...
    let out = rig.press(NAV_LPAR, 100);
    assert_eq!(out.reports.as_slice(), [kb(SHIFT, &[KeyCode::N9])]);
    // ...and leave in the same report, so shift never leaks.
    let out = rig.release(NAV_LPAR, 150);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);

    // The next key is not shifted.
    let out = rig.press(NAV_LEFT, 200);
    assert_eq!(out.reports.as_slice(), [kb(NONE, &[KeyCode::LEFT])]);
}

#[test]
fn chord_belongs_to_the_most_recent_key_still_held() {
    let mut rig = Rig::corne();
    let _ = rig.press(MO_NAV, 0);

    let _ = rig.press(NAV_LPAR, 100);
    // An unshifted key pressed on top drops the chord of the older key.
    let out = rig.press(NAV_LEFT, 150);
    assert_eq!(
        out.reports.as_slice(),
        [kb(NONE, &[KeyCode::N9, KeyCode::LEFT])]
    );
    let out = rig.release(NAV_LPAR, 200);
    assert_eq!(out.reports.as_slice(), [kb(NONE, &[KeyCode::LEFT])]);
    let out = rig.release(NAV_LEFT, 250);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);

    // Rolling `(` into `)` keeps shift down until both are up.
    let _ = rig.press(NAV_LPAR, 300);
    let out = rig.press(NAV_RPAR, 330);
    assert_eq!(
        out.reports.as_slice(),
        [kb(SHIFT, &[KeyCode::N9, KeyCode::N0])]
    );
    let out = rig.release(NAV_LPAR, 360);
    assert_eq!(out.reports.as_slice(), [kb(SHIFT, &[KeyCode::N0])]);
    let out = rig.release(NAV_RPAR, 390);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
}

#[test]
fn explicit_modifier_survives_a_chorded_key() {
    let mut rig = Rig::corne();
    rig.set_key(
        0,
        Q,
        Action::key_with_mods(KeyCode::Q, Modifiers::LCTRL | Modifiers::LALT),
    );

    let _ = rig.press(LSHIFT, 0);
    let out = rig.press(Q, 500);
    assert_eq!(
        out.reports.as_slice(),
        [kb(
            SHIFT | Modifiers::LCTRL | Modifiers::LALT,
            &[KeyCode::Q]
        )]
    );
    let out = rig.release(Q, 550);
    assert_eq!(out.reports.as_slice(), [kb(SHIFT, &[])]);
}

#[test]
fn modifier_only_chord_is_held_like_a_modifier() {
    let mut rig = Rig::corne();
    rig.set_key(
        0,
        Q,
        Action::key_with_mods(KeyCode::NONE, Modifiers::LCTRL | SHIFT),
    );

    let _ = rig.press(Q, 0);
    let out = rig.press(W, 500);
    assert_eq!(
        out.reports.as_slice(),
        [kb(Modifiers::LCTRL | SHIFT, &[KeyCode::W])]
    );
    let _ = rig.release(W, 520);
    let out = rig.release(Q, 550);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
}

/// `report` with `keys` added to the overflow bitmap.
fn overflow(mut report: HidReport, keys: &[KeyCode]) -> HidReport {
    for key in keys {
        let usage = key.hid_usage().expect("a keyboard page key");
        report.overflow[usize::from(usage / 8)] |= 1 << (usage % 8);
    }
    report
}

const FIRST_SIX: [KeyCode; 6] = [
    KeyCode::Q,
    KeyCode::W,
    KeyCode::E,
    KeyCode::R,
    KeyCode::T,
    KeyCode::Y,
];

#[test]
fn seventh_key_goes_to_overflow_and_stays_there() {
    let mut rig = Rig::corne();
    for (at, key) in [Q, W, E, R, T, Y].into_iter().enumerate() {
        let _ = rig.press(key, at as u64 * 10);
    }
    assert_eq!(rig.engine.current_report(), kb(NONE, &FIRST_SIX));

    let out = rig.press(U, 60);
    assert_eq!(
        out.reports.as_slice(),
        [overflow(kb(NONE, &FIRST_SIX), &[KeyCode::U])]
    );

    // A freed slot does not pull the overflow key back in; the keyboard
    // report stays packed.
    let rest = [KeyCode::W, KeyCode::E, KeyCode::R, KeyCode::T, KeyCode::Y];
    let out = rig.release(Q, 100);
    assert_eq!(
        out.reports.as_slice(),
        [overflow(kb(NONE, &rest), &[KeyCode::U])]
    );

    // The next new key takes the free slot.
    let out = rig.press(I, 110);
    let mut with_i = rest.to_vec();
    with_i.push(KeyCode::I);
    assert_eq!(
        out.reports.as_slice(),
        [overflow(kb(NONE, &with_i), &[KeyCode::U])]
    );

    let out = rig.release(U, 120);
    assert_eq!(out.reports.as_slice(), [kb(NONE, &with_i)]);
    for (at, key) in [W, E, R, T, Y, I].into_iter().enumerate() {
        let _ = rig.release(key, 200 + at as u64);
    }
    assert!(rig.engine.is_idle());
}

#[test]
fn key_beyond_the_overflow_bitmap_waits_for_a_free_slot() {
    let mut rig = Rig::corne();
    rig.set_key(0, O, Action::key(KeyCode::F13));
    for (at, key) in [Q, W, E, R, T, Y].into_iter().enumerate() {
        let _ = rig.press(key, at as u64 * 10);
    }
    let out = rig.press(O, 60);
    assert!(out.reports.is_empty(), "F13 cannot overflow");
    let out = rig.press(I, 70);
    assert_eq!(
        out.reports.as_slice(),
        [overflow(kb(NONE, &FIRST_SIX), &[KeyCode::I])]
    );

    // The waiting key is older than I, so it takes the freed slot.
    let out = rig.release(Q, 80);
    assert_eq!(
        out.reports.as_slice(),
        [overflow(
            kb(
                NONE,
                &[
                    KeyCode::W,
                    KeyCode::E,
                    KeyCode::R,
                    KeyCode::T,
                    KeyCode::Y,
                    KeyCode::F13
                ]
            ),
            &[KeyCode::I]
        )]
    );
}

#[test]
fn every_key_can_be_held_at_once() {
    let mut rig = Rig::corne();
    let count = rig.config.key_count;
    let usage = |key: u8| KeyCode(0x04 + u16::from(key));
    for key in 0..count {
        rig.set_key(0, key, Action::key(usage(key)));
    }

    for key in 0..count {
        let out = rig.press(key, u64::from(key) * 10);
        let [report] = out.reports.as_slice() else {
            panic!("key {key}: expected one report");
        };
        for held in 0..count {
            let usage = usage(held).hid_usage().unwrap();
            assert_eq!(report.contains(usage), held <= key, "key {key}");
            assert!(!(report.keys.contains(&usage) && report.overflow_contains(usage)));
        }
    }
    let first_six: Vec<KeyCode> = (0..6).map(usage).collect();
    let rest: Vec<KeyCode> = (6..count).map(usage).collect();
    assert_eq!(
        rig.engine.current_report(),
        overflow(kb(NONE, &first_six), &rest)
    );

    for key in 0..count {
        let _ = rig.release(key, 1_000 + u64::from(key));
    }
    assert!(rig.engine.is_idle());
}

#[test]
fn same_usage_on_two_keys_is_reported_once_until_both_are_up() {
    let mut rig = Rig::corne();
    rig.set_key(0, W, Action::key(KeyCode::Q));

    let _ = rig.press(Q, 0);
    let out = rig.press(W, 10);
    assert!(out.reports.is_empty(), "nothing changed for the host");
    let out = rig.release(Q, 20);
    assert!(out.reports.is_empty());
    let out = rig.release(W, 30);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
}

/// Puts `first` on Q and `second` on W.
fn rig_with(first: Action, second: Action) -> Rig {
    let mut rig = Rig::corne();
    rig.set_key(0, Q, first);
    rig.set_key(0, W, second);
    rig
}

#[test]
fn same_usage_with_another_chord_is_pressed_again() {
    let plus = Action::key_with_mods(KeyCode::EQUAL, SHIFT);
    let equal = Action::key(KeyCode::EQUAL);
    let lpar = Action::key_with_mods(KeyCode::N9, SHIFT);
    let nine = Action::key(KeyCode::N9);
    for (first, second, code, first_mods, second_mods) in [
        (plus, equal, KeyCode::EQUAL, SHIFT, NONE),
        (equal, plus, KeyCode::EQUAL, NONE, SHIFT),
        (lpar, nine, KeyCode::N9, SHIFT, NONE),
    ] {
        let mut rig = rig_with(first, second);
        let out = rig.press(Q, 0);
        assert_eq!(out.reports.as_slice(), [kb(first_mods, &[code])]);
        // The usage goes up, then down again under the new chord.
        let out = rig.press(W, 10);
        assert_eq!(
            out.reports.as_slice(),
            [kb(first_mods, &[]), kb(second_mods, &[code])]
        );
        // Releasing the older key changes nothing for the host.
        let out = rig.release(Q, 20);
        assert!(out.reports.is_empty());
        let out = rig.release(W, 30);
        assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
    }
}

#[test]
fn releasing_the_newer_of_two_chords_on_one_usage_gives_no_key_down() {
    let mut rig = rig_with(
        Action::key_with_mods(KeyCode::EQUAL, SHIFT),
        Action::key(KeyCode::EQUAL),
    );
    let _ = rig.press(Q, 0);
    let _ = rig.press(W, 10);
    // The older key's chord comes back, but the usage stays down.
    let out = rig.release(W, 20);
    assert_eq!(out.reports.as_slice(), [kb(SHIFT, &[KeyCode::EQUAL])]);
    let out = rig.release(Q, 30);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
}

#[test]
fn chorded_repeat_under_a_held_modifier_is_pressed_again() {
    let mut rig = rig_with(
        Action::key_with_mods(KeyCode::EQUAL, SHIFT),
        Action::key(KeyCode::EQUAL),
    );
    let _ = rig.press(LSHIFT, 0);
    let _ = rig.press(Q, 500);
    // Shift stays down throughout, yet the second key is a new key-down.
    let out = rig.press(W, 510);
    assert_eq!(
        out.reports.as_slice(),
        [kb(SHIFT, &[]), kb(SHIFT, &[KeyCode::EQUAL])]
    );
}

#[test]
fn retrigger_inside_a_hold_tap_replay_keeps_both_key_downs() {
    let mut rig = rig_with(
        Action::key_with_mods(KeyCode::EQUAL, SHIFT),
        Action::key(KeyCode::EQUAL),
    );
    let _ = rig.press(F, 1000);
    let _ = rig.press(Q, 1010);
    let _ = rig.press(W, 1020);
    // Rolling off F first makes it a tap; the replay types `+` then `=`.
    let out = rig.release(F, 1030);
    assert_eq!(
        out.reports.as_slice(),
        [
            kb(NONE, &[KeyCode::F]),
            kb(SHIFT, &[KeyCode::F, KeyCode::EQUAL]),
            kb(SHIFT, &[KeyCode::F]),
            kb(NONE, &[KeyCode::F, KeyCode::EQUAL]),
            kb(NONE, &[KeyCode::EQUAL]),
        ]
    );
}

#[test]
fn overflow_key_with_another_chord_is_pressed_again() {
    let mut rig = Rig::corne();
    rig.set_key(0, I, Action::key_with_mods(KeyCode::EQUAL, SHIFT));
    rig.set_key(0, O, Action::key(KeyCode::EQUAL));
    for (at, key) in [Q, W, E, R, T, Y].into_iter().enumerate() {
        let _ = rig.press(key, at as u64 * 10);
    }
    let six = kb(NONE, &FIRST_SIX);
    let _ = rig.press(I, 100);
    assert_eq!(
        rig.engine.current_report(),
        overflow(kb(SHIFT, &FIRST_SIX), &[KeyCode::EQUAL])
    );
    let out = rig.press(O, 110);
    assert_eq!(
        out.reports.as_slice(),
        [kb(SHIFT, &FIRST_SIX), overflow(six, &[KeyCode::EQUAL])]
    );
    let out = rig.release(I, 120);
    assert!(out.reports.is_empty());
    let out = rig.release(O, 130);
    assert_eq!(out.reports.as_slice(), [six]);
}

#[test]
fn modifier_only_chords_never_retrigger() {
    let mut rig = rig_with(
        Action::key_with_mods(KeyCode::NONE, Modifiers::LCTRL),
        Action::key_with_mods(KeyCode::NONE, SHIFT),
    );
    let _ = rig.press(Q, 0);
    let out = rig.press(W, 10);
    assert_eq!(out.reports.as_slice(), [kb(Modifiers::LCTRL | SHIFT, &[])]);
}

#[test]
fn consumer_key_sets_the_consumer_usage() {
    let mut rig = Rig::corne();
    let _ = rig.press(MO_NAV, 0);

    let out = rig.press(NAV_PLAY_PAUSE, 100);
    let expected = HidReport {
        consumer_usage: 0x00CD,
        ..HidReport::EMPTY
    };
    assert_eq!(out.reports.as_slice(), [expected]);
    assert_eq!(expected.consumer_bytes(), [0xCD, 0x00]);
    assert_eq!(expected.keyboard_bytes(), [0; 8]);
    assert!(expected.consumer_changed(&HidReport::EMPTY));
    assert!(!expected.keyboard_changed(&HidReport::EMPTY));

    let out = rig.release(NAV_PLAY_PAUSE, 150);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
}

/// A consumer report with `mods` held in the keyboard report.
fn consumer(mods: Modifiers, keys: &[KeyCode], usage: u16) -> HidReport {
    HidReport {
        consumer_usage: usage,
        ..kb(mods, keys)
    }
}

const VOL_UP: u16 = 0x00E9;

#[test]
fn consumer_key_sends_its_own_modifiers() {
    let mut rig = Rig::corne();
    let shift_alt = SHIFT | Modifiers::LALT;
    rig.set_key(0, Q, Action::key_with_mods(KeyCode::C_VOL_UP, shift_alt));

    let out = rig.press(Q, 0);
    assert_eq!(out.reports.as_slice(), [consumer(shift_alt, &[], VOL_UP)]);
    let out = rig.release(Q, 50);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
}

#[test]
fn consumer_and_keyboard_chords_follow_the_most_recent_key() {
    let mut rig = Rig::corne();
    let shift_alt = SHIFT | Modifiers::LALT;
    rig.set_key(0, Q, Action::key_with_mods(KeyCode::C_VOL_UP, shift_alt));
    rig.set_key(0, W, Action::key_with_mods(KeyCode::W, Modifiers::LCTRL));

    let _ = rig.press(Q, 0);
    let out = rig.press(W, 10);
    assert_eq!(
        out.reports.as_slice(),
        [consumer(Modifiers::LCTRL, &[KeyCode::W], VOL_UP)]
    );
    let out = rig.release(W, 20);
    assert_eq!(out.reports.as_slice(), [consumer(shift_alt, &[], VOL_UP)]);
    let _ = rig.release(Q, 30);

    let _ = rig.press(W, 100);
    let out = rig.press(Q, 110);
    assert_eq!(
        out.reports.as_slice(),
        [consumer(shift_alt, &[KeyCode::W], VOL_UP)]
    );
}

#[test]
fn consumer_chord_adds_to_held_modifiers() {
    let mut rig = Rig::corne();
    rig.set_key(0, Q, Action::key_with_mods(KeyCode::C_VOL_UP, SHIFT));
    rig.set_key(0, W, Action::key_with_mods(KeyCode::NONE, Modifiers::LCTRL));

    let _ = rig.press(W, 0);
    let out = rig.press(Q, 10);
    assert_eq!(
        out.reports.as_slice(),
        [consumer(Modifiers::LCTRL | SHIFT, &[], VOL_UP)]
    );
    let out = rig.release(Q, 20);
    assert_eq!(out.reports.as_slice(), [kb(Modifiers::LCTRL, &[])]);
}

#[test]
fn consumer_usage_with_another_chord_is_pressed_again() {
    let mut rig = rig_with(
        Action::key(KeyCode::C_VOL_UP),
        Action::key_with_mods(KeyCode::C_VOL_UP, SHIFT),
    );
    let _ = rig.press(Q, 0);
    let out = rig.press(W, 10);
    assert_eq!(
        out.reports.as_slice(),
        [HidReport::EMPTY, consumer(SHIFT, &[], VOL_UP)]
    );
    let out = rig.release(Q, 20);
    assert!(out.reports.is_empty());
}

#[test]
fn keyboard_bytes_are_the_boot_report() {
    let report = kb(SHIFT | GUI, &[KeyCode::A, KeyCode::N9]);
    assert_eq!(
        report.keyboard_bytes(),
        [0x0A, 0x00, 0x04, 0x26, 0x00, 0x00, 0x00, 0x00]
    );
    assert!(report.keyboard_changed(&HidReport::EMPTY));
    assert!(!report.consumer_changed(&HidReport::EMPTY));
    assert!(!report.is_empty());
    assert!(HidReport::default().is_empty());
}

#[test]
fn system_keys_queue_system_events() {
    let mut rig = Rig::corne();
    rig.set_key(1, Q, Action::OutputToggle);
    rig.set_key(1, W, Action::Bootloader);
    rig.set_key(1, E, Action::SleepNow);
    rig.set_key(1, R, Action::BtClear);
    let _ = rig.press(MO_NAV, 0);

    let cases = [
        (NAV_BT_SEL_0, SystemEvent::BtSelect(0)),
        (17, SystemEvent::BtSelect(1)),
        (29, SystemEvent::BtSelect(2)),
        (R, SystemEvent::BtClear),
        (Q, SystemEvent::OutputToggle),
        (W, SystemEvent::Bootloader(None)),
        (E, SystemEvent::SleepNow),
    ];
    for (at, (key, event)) in cases.into_iter().enumerate() {
        let at = 100 + at as u64 * 100;
        let out = rig.press(key, at);
        assert_eq!(out.system_events.as_slice(), [event]);
        assert!(out.reports.is_empty());
        // The event fires on press only.
        let out = rig.release(key, at + 50);
        assert!(out.is_empty());
    }
}

#[test]
fn factory_system_layer_needs_both_layer_keys() {
    let cases = [
        (11, SystemEvent::BtClear),
        (23, SystemEvent::Bootloader(Some(Component::Left))),
        (35, SystemEvent::Bootloader(Some(Component::Right))),
    ];
    for (first, second) in [(MO_NAV, MO_NUM), (MO_NUM, MO_NAV)] {
        for (key, event) in cases {
            let mut rig = Rig::corne();

            // One layer key alone never reaches a system key.
            let _ = rig.press(first, 0);
            assert!(rig.press(key, 10).system_events.is_empty());
            let _ = rig.release(key, 20);

            let _ = rig.press(second, 30);
            assert_eq!(rig.press(key, 40).system_events.as_slice(), [event]);
            let _ = rig.release(key, 50);

            // Releasing the second key leaves the system layer.
            let _ = rig.release(second, 60);
            assert!(rig.press(key, 70).system_events.is_empty());
            let _ = rig.release(key, 80);
            let _ = rig.release(first, 90);
            assert!(rig.engine.is_idle());
        }
    }
}

#[test]
fn bootloader_target_does_not_depend_on_which_half_presses_it() {
    // Outer top-row keys of the left and right halves.
    for key in [0, 11] {
        for (action, target) in [
            (Action::BootloaderOn(Component::Left), Some(Component::Left)),
            (
                Action::BootloaderOn(Component::Right),
                Some(Component::Right),
            ),
            (
                Action::BootloaderOn(Component::Dongle),
                Some(Component::Dongle),
            ),
            (Action::Bootloader, None),
        ] {
            let mut rig = Rig::corne();
            rig.set_key(0, key, action);
            assert_eq!(
                rig.press(key, 100).system_events.as_slice(),
                [SystemEvent::Bootloader(target)],
                "key {key}, {action:?}"
            );
            assert!(rig.release(key, 150).is_empty());
        }
    }
}

#[test]
fn bt_disconnect_keys_queue_the_profile_to_disconnect() {
    let mut rig = Rig::corne();
    let keys = [Q, W, E, R];
    for (profile, key) in keys.into_iter().enumerate() {
        rig.set_key(0, key, Action::BtDisconnect(profile as u8));
    }

    for (profile, key) in keys.into_iter().enumerate() {
        let at = 100 + profile as u64 * 100;
        let out = rig.press(key, at);
        assert_eq!(
            out.system_events.as_slice(),
            [SystemEvent::BtDisconnect(profile as u8)]
        );
        assert!(out.reports.is_empty(), "nothing is typed");
        assert_eq!(rig.deadline(), None);

        // The event fires on press only.
        let out = rig.release(key, at + 50);
        assert!(out.is_empty());
    }
    assert!(rig.engine.is_idle());

    // It is a different event than selecting or clearing a profile.
    let _ = rig.press(MO_NAV, 1_000);
    let out = rig.press(NAV_BT_SEL_0, 1_010);
    assert_eq!(out.system_events.as_slice(), [SystemEvent::BtSelect(0)]);
    assert_ne!(SystemEvent::BtDisconnect(0), SystemEvent::BtSelect(0));
    assert_ne!(SystemEvent::BtDisconnect(0), SystemEvent::BtClear);
}

#[test]
fn bt_disconnect_works_from_a_layer_and_under_a_held_key() {
    let mut rig = Rig::corne();
    rig.set_key(1, Q, Action::BtDisconnect(2));

    // Not on the base layer: `Q` types q there.
    assert_eq!(rig.tap(Q, 0).first(), Some(&kb(NONE, &[KeyCode::Q])));

    // On the nav layer, with another key held, it only queues the event
    // and leaves the report alone.
    let out = rig.press(W, 100);
    assert_eq!(out.reports.as_slice(), [kb(NONE, &[KeyCode::W])]);
    let _ = rig.press(MO_NAV, 110);
    let out = rig.press(Q, 120);
    assert_eq!(out.system_events.as_slice(), [SystemEvent::BtDisconnect(2)]);
    assert!(out.reports.is_empty());
    assert_eq!(rig.engine.current_report(), kb(NONE, &[KeyCode::W]));

    // Released after the layer went away, it still does nothing.
    let _ = rig.release(MO_NAV, 130);
    assert!(rig.release(Q, 140).is_empty());
    let out = rig.release(W, 150);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
    assert!(rig.engine.is_idle());
}

// ---------------------------------------------------------------------
// Layers
// ---------------------------------------------------------------------

#[test]
fn momentary_layer_is_active_while_held() {
    let mut rig = Rig::corne();
    assert_eq!(rig.engine.active_layer_mask(), 0b001);

    let out = rig.press(MO_NAV, 0);
    assert!(out.reports.is_empty());
    assert_eq!(out.active_layer_mask, 0b011);
    assert_eq!(rig.engine.active_layer_mask(), 0b011);
    assert_eq!(rig.engine.highest_active_layer(), 1);

    assert_eq!(rig.tap(NAV_MINUS, 100)[0], kb(NONE, &[KeyCode::MINUS]));

    let out = rig.release(MO_NAV, 200);
    assert_eq!(out.active_layer_mask, 0b001);
    assert_eq!(rig.tap(NAV_MINUS, 300)[0], kb(NONE, &[KeyCode::U]));
    assert!(rig.engine.is_idle());
}

#[test]
fn transparent_falls_through_to_the_next_lower_active_layer() {
    let mut rig = Rig::corne();
    // Reach num, not the system layer, with nav held.
    rig.set_key(1, MO_NUM, Action::Transparent);

    // Nav has `&trans` at the position of `O`.
    let _ = rig.press(MO_NAV, 0);
    assert_eq!(rig.tap(O, 100)[0], kb(NONE, &[KeyCode::O]));

    // Num over nav: num is transparent at `MINUS`, so nav shows through;
    // both are transparent at `O`, so base shows through.
    let out = rig.press(MO_NUM, 200);
    assert_eq!(out.active_layer_mask, 0b111);
    assert_eq!(rig.tap(Q, 300)[0], kb(NONE, &[KeyCode::N1]));
    assert_eq!(rig.tap(NAV_MINUS, 400)[0], kb(NONE, &[KeyCode::MINUS]));
    assert_eq!(rig.tap(O, 500)[0], kb(NONE, &[KeyCode::O]));

    // With nav released, num falls through to base.
    let out = rig.release(MO_NAV, 600);
    assert_eq!(out.active_layer_mask, 0b101);
    assert_eq!(rig.tap(NAV_MINUS, 700)[0], kb(NONE, &[KeyCode::U]));
}

#[test]
fn transparent_on_every_layer_does_nothing() {
    let mut rig = Rig::corne();
    rig.set_key(0, Q, Action::Transparent);
    assert!(rig.press(Q, 0).is_empty());
    assert!(rig.release(Q, 50).is_empty());

    rig.set_key(0, Q, Action::NoOp);
    assert!(rig.press(Q, 100).is_empty());
    assert!(rig.release(Q, 150).is_empty());
}

#[test]
fn no_op_blocks_fall_through() {
    let mut rig = Rig::corne();
    rig.set_key(1, Q, Action::NoOp);
    let _ = rig.press(MO_NAV, 0);
    assert!(rig.press(Q, 100).is_empty());
    assert!(rig.release(Q, 150).is_empty());
}

#[test]
fn release_undoes_the_action_that_was_pressed() {
    let mut rig = Rig::corne();
    let _ = rig.press(MO_NAV, 0);
    let out = rig.press(NAV_MINUS, 100);
    assert_eq!(out.reports.as_slice(), [kb(NONE, &[KeyCode::MINUS])]);

    // The layer goes away while the key is still down.
    let out = rig.release(MO_NAV, 150);
    assert!(out.reports.is_empty(), "MINUS stays down");
    assert_eq!(out.active_layer_mask, 0b001);

    // The release releases MINUS, not the `U` now at that position.
    let out = rig.release(NAV_MINUS, 200);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
    assert!(rig.engine.is_idle());
}

#[test]
fn release_survives_a_config_change() {
    let mut rig = Rig::corne();
    let _ = rig.press(Q, 0);
    rig.set_key(0, Q, Action::MomentaryLayer(1));

    let out = rig.release(Q, 100);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
    assert_eq!(out.active_layer_mask, 0b001);
}

#[test]
fn toggle_layer_stays_on_until_toggled_again() {
    let mut rig = Rig::corne();
    rig.set_key(0, Q, Action::ToggleLayer(2));
    // Num is transparent here, so the toggle key stays reachable.
    assert_eq!(rig.config.action_at(2, Q), Action::key(KeyCode::N1));
    rig.set_key(2, Q, Action::Transparent);

    let out = rig.press(Q, 0);
    assert_eq!(out.active_layer_mask, 0b101);
    let out = rig.release(Q, 50);
    assert_eq!(out.active_layer_mask, 0b101, "release does not toggle");
    assert!(rig.engine.is_idle(), "a toggled layer is not a held key");

    assert_eq!(rig.tap(W, 100)[0], kb(NONE, &[KeyCode::N2]));

    let out = rig.press(Q, 200);
    assert_eq!(out.active_layer_mask, 0b001);
    let _ = rig.release(Q, 250);
    assert_eq!(rig.tap(W, 300)[0], kb(NONE, &[KeyCode::W]));
}

#[test]
fn toggled_and_momentary_layers_combine() {
    let mut rig = Rig::corne();
    // Reach num, not the system layer, with nav on.
    rig.set_key(1, MO_NUM, Action::Transparent);
    rig.set_key(0, Q, Action::ToggleLayer(1));

    let _ = rig.tap(Q, 0);
    assert_eq!(rig.engine.active_layer_mask(), 0b011);

    // Holding `&mo 1` on top and releasing it leaves the toggle on.
    let _ = rig.press(MO_NAV, 100);
    assert_eq!(rig.engine.active_layer_mask(), 0b011);
    let _ = rig.release(MO_NAV, 150);
    assert_eq!(rig.engine.active_layer_mask(), 0b011);

    let _ = rig.press(MO_NUM, 200);
    assert_eq!(rig.engine.active_layer_mask(), 0b111);
    let _ = rig.release(MO_NUM, 250);
    assert_eq!(rig.engine.active_layer_mask(), 0b011);
}

#[test]
fn base_layer_cannot_be_toggled_off_and_bad_layers_are_ignored() {
    let mut rig = Rig::corne();
    // Written directly: `set_key` rejects the out-of-range layers.
    rig.config.layers[0][usize::from(Q)] = Action::ToggleLayer(0);
    rig.config.layers[0][usize::from(W)] = Action::ToggleLayer(8);
    rig.config.layers[0][usize::from(E)] = Action::MomentaryLayer(200);

    for (at, key) in [Q, W, E].into_iter().enumerate() {
        let out = rig.press(key, at as u64 * 100);
        assert!(out.is_empty());
        assert_eq!(out.active_layer_mask, 0b001);
        let _ = rig.release(key, at as u64 * 100 + 50);
    }
    assert!(rig.engine.is_idle());
}

#[test]
fn lock_layer_replaces_toggles_and_zero_returns_to_base() {
    let mut rig = Rig::corne();
    rig.set_key(0, Q, Action::ToggleLayer(1));
    let _ = rig.tap(Q, 0);
    assert_eq!(rig.engine.active_layer_mask(), 0b011);

    rig.engine.lock_layer(2);
    assert_eq!(rig.engine.locked_layer(), 2);
    assert_eq!(rig.engine.active_layer_mask(), 0b101);
    assert_eq!(rig.tap(W, 100)[0], kb(NONE, &[KeyCode::N2]));

    rig.engine.lock_layer(MAX_LAYERS as u8);
    assert_eq!(rig.engine.locked_layer(), 2, "a missing layer is ignored");

    rig.engine.lock_layer(0);
    assert_eq!(rig.engine.locked_layer(), 0);
    assert_eq!(rig.engine.active_layer_mask(), 0b001);
    assert_eq!(rig.tap(W, 200)[0], kb(NONE, &[KeyCode::W]));
}

#[test]
fn lock_layer_keeps_held_layers_and_keys() {
    let mut rig = Rig::corne();
    let _ = rig.press(MO_NAV, 0);
    let _ = rig.press(W, 10);
    assert_eq!(rig.engine.current_report(), kb(NONE, &[KeyCode::F2]));

    rig.engine.lock_layer(2);
    assert_eq!(rig.engine.active_layer_mask(), 0b111, "nav is still held");
    // W keeps the F2 its press sent.
    let out = rig.release(W, 20);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
    // The higher locked layer wins over the held one.
    assert_eq!(rig.tap(E, 30)[0], kb(NONE, &[KeyCode::N3]));

    let out = rig.release(MO_NAV, 100);
    assert_eq!(out.active_layer_mask, 0b101);
    // Holding and releasing the locked layer's own key leaves it locked.
    let _ = rig.press(MO_NUM, 200);
    let out = rig.release(MO_NUM, 250);
    assert_eq!(out.active_layer_mask, 0b101);

    let _ = rig.engine.reset();
    assert_eq!(rig.engine.locked_layer(), 0);
    assert_eq!(rig.engine.active_layer_mask(), 0b001);
}

#[test]
fn a_toggle_key_switches_a_locked_layer_off() {
    let mut rig = Rig::corne();
    rig.set_key(0, Q, Action::ToggleLayer(2));
    rig.set_key(2, Q, Action::ToggleLayer(2));
    rig.engine.lock_layer(2);
    let _ = rig.tap(Q, 0);
    assert_eq!(rig.engine.active_layer_mask(), 0b001);
    assert_eq!(rig.engine.locked_layer(), 0);
}

#[test]
fn a_layer_toggled_by_key_shows_as_locked() {
    let mut rig = Rig::corne();
    rig.set_key(0, Q, Action::ToggleLayer(2));
    let _ = rig.tap(Q, 0);
    assert_eq!(rig.engine.locked_layer(), 2);
}

// ---------------------------------------------------------------------
// Leaving a computer
// ---------------------------------------------------------------------

#[test]
fn leaving_a_host_keeps_the_layer_and_lets_go_of_the_rest() {
    let mut rig = Rig::corne();
    let _ = rig.press(MO_NAV, 0);
    let _ = rig.press(NAV_LEFT, 10);
    assert_eq!(rig.engine.leave_host(), Some(HidReport::EMPTY));
    assert_eq!(rig.engine.active_layer_mask(), 0b011, "nav is still held");
    assert!(rig.release(NAV_LEFT, 20).is_empty());
    let _ = rig.release(MO_NAV, 30);
    assert_eq!(rig.engine.active_layer_mask(), 0b001);
}

#[test]
fn a_key_left_behind_ignores_presses_until_it_is_released() {
    let mut rig = Rig::corne();
    let _ = rig.press(W, 0);
    assert_eq!(rig.engine.leave_host(), Some(HidReport::EMPTY));
    // A split half that reconnects repeats the keys it holds as presses.
    assert!(rig.press(W, 10).is_empty());
    assert!(rig.release(W, 20).is_empty());
    assert_eq!(
        rig.press(W, 30).reports.as_slice(),
        [kb(NONE, &[KeyCode::W])]
    );
}

#[test]
fn a_key_left_behind_is_taken_again_once_seen_up() {
    let mut rig = Rig::corne();
    let _ = rig.press(W, 0);
    let _ = rig.engine.leave_host();
    // Its release was lost with the link, but the half's state shows it up.
    rig.engine.keys_up(mask(&[W]));
    assert_eq!(
        rig.press(W, 30).reports.as_slice(),
        [kb(NONE, &[KeyCode::W])]
    );
}

#[test]
fn leaving_a_host_drops_an_undecided_hold_tap_without_typing() {
    let mut rig = Rig::corne();
    assert!(rig.press(F, 0).is_empty());
    assert!(rig.press(W, 10).is_empty());
    assert_eq!(rig.engine.leave_host(), None);
    assert_eq!(rig.deadline(), None);
    assert!(rig.tick(1_000).is_empty());
    assert!(rig.release(F, 1_010).is_empty());
    assert!(rig.release(W, 1_020).is_empty());
    assert!(rig.engine.is_idle());
}

#[test]
fn leaving_a_host_drops_a_pending_combo_without_typing() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], COMBO_ACTION);
    assert!(rig.press(Q, 0).is_empty());
    assert_eq!(rig.engine.leave_host(), None);
    assert!(rig.tick(1_000).is_empty());
    assert!(rig.release(Q, 1_010).is_empty());
    assert!(rig.engine.is_idle());
}

#[test]
fn leaving_a_host_keeps_a_layer_held_by_a_combo() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], Action::MomentaryLayer(1));
    let _ = rig.press(Q, 0);
    let _ = rig.press(W, 10);
    let _ = rig.press(NAV_LEFT, 20);
    assert_eq!(rig.engine.leave_host(), Some(HidReport::EMPTY));
    assert_eq!(rig.engine.active_layer_mask(), 0b011);
    assert!(rig.release(NAV_LEFT, 30).is_empty());
    let _ = rig.release(Q, 40);
    assert_eq!(rig.engine.active_layer_mask(), 0b001);
    let _ = rig.release(W, 50);
    assert!(rig.engine.is_idle());
}

#[test]
fn leaving_a_host_lets_go_of_a_layer_whose_release_waited() {
    let mut rig = Rig::corne();
    rig.set_test_profile(plain_profile(HoldTapFlavor::HoldPreferred));
    rig.set_key(
        1,
        Q,
        Action::HoldTap {
            profile_id: TEST_PROFILE,
            hold_code: KeyCode::LCTRL,
            hold_mods: NONE,
            tap_code: KeyCode::Q,
            tap_mods: NONE,
        },
    );
    let _ = rig.press(MO_NAV, 0);
    assert!(rig.press(Q, 10).is_empty());
    // The release of nav waits behind the undecided hold-tap.
    let _ = rig.release(MO_NAV, 20);
    assert_eq!(rig.engine.leave_host(), None);
    assert_eq!(rig.engine.active_layer_mask(), 0b001);
}

#[test]
fn letting_go_of_some_keys_keeps_the_others() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], COMBO_ACTION);
    let _ = rig.press(Q, 0);
    let _ = rig.press(W, 10);
    let _ = rig.press(E, 20);
    assert_eq!(rig.engine.leave_keys(mask(&[E])), Some(CAPS));
    let _ = rig.release(E, 30);
    let _ = rig.press(R, 40);
    assert_eq!(
        rig.engine.leave_keys(mask(&[Q])),
        Some(kb(NONE, &[KeyCode::R]))
    );
}

#[test]
fn letting_go_of_other_keys_keeps_an_undecided_hold_tap_and_combo() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], COMBO_ACTION);
    assert!(rig.press(Q, 0).is_empty());
    assert_eq!(rig.engine.leave_keys(mask(&[E])), None);
    assert!(!rig.press(W, 10).is_empty(), "the combo still fires");

    let mut rig = Rig::corne();
    assert!(rig.press(F, 0).is_empty());
    assert_eq!(rig.engine.leave_keys(mask(&[W])), None);
    assert!(!rig.tick(1_000).is_empty(), "F still becomes a hold");
}

#[test]
fn marked_keys_are_those_not_released_since() {
    let mut rig = Rig::corne();
    let _ = rig.press(W, 0);
    let _ = rig.press(Q, 10);
    rig.engine.mark_held();
    let _ = rig.release(W, 20);
    let _ = rig.press(W, 30);
    // A dropped link is not a release.
    let _ = rig.engine.drop_key(Q, 40, &rig.config);
    let _ = rig.press(Q, 50);
    assert_eq!(rig.engine.marked(), mask(&[Q]));
}

#[test]
fn combos_see_the_locked_layer() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], COMBO_ACTION);
    rig.config.combos[0].layer_mask = 0b100;

    rig.engine.lock_layer(2);
    assert!(rig.press(Q, 0).is_empty());
    let out = rig.press(W, 10);
    assert_eq!(out.reports.as_slice(), [CAPS]);
}

// ---------------------------------------------------------------------
// Bilateral home-row mods (profiles `hml` and `hmr` of the factory layout)
// ---------------------------------------------------------------------

#[test]
fn same_hand_roll_within_prior_idle_is_a_tap_at_once() {
    let mut rig = Rig::corne();

    let out = rig.press(D, 0);
    assert_eq!(out.reports.as_slice(), [kb(NONE, &[KeyCode::D])]);

    // `F` 50 ms after `D`: inside `require_prior_idle_ms` (150 ms), so it
    // types `f` without waiting for anything.
    let out = rig.press(F, 50);
    assert_eq!(
        out.reports.as_slice(),
        [kb(NONE, &[KeyCode::D, KeyCode::F])]
    );
    assert_eq!(rig.deadline(), None, "nothing left undecided");

    let out = rig.release(D, 80);
    assert_eq!(out.reports.as_slice(), [kb(NONE, &[KeyCode::F])]);
    let out = rig.release(F, 120);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
    assert!(rig.engine.is_idle());
}

#[test]
fn prior_idle_window_ends_after_require_prior_idle_ms() {
    let mut rig = Rig::corne();
    let _ = rig.tap(D, 0);

    // 149 ms after the press of `D`: still a tap.
    let out = rig.press(F, 149);
    assert_eq!(out.reports.as_slice(), [kb(NONE, &[KeyCode::F])]);
    let _ = rig.release(F, 170);

    // 150 ms after the press of `F`: undecided again.
    let out = rig.press(F, 149 + 175);
    assert!(out.reports.is_empty());
    assert_eq!(rig.deadline(), Some(149 + 175 + 280));
}

#[test]
fn modifier_key_does_not_count_as_prior_typing() {
    let mut rig = Rig::corne();
    let _ = rig.press(LSHIFT, 0);

    let out = rig.press(F, 50);
    assert!(out.reports.is_empty());
    assert_eq!(rig.deadline(), Some(330), "undecided");
}

#[test]
fn opposite_hand_key_resolves_balanced_hold() {
    let mut rig = Rig::corne();

    // `F` is undecided; nothing is sent yet.
    let out = rig.press(F, 0);
    assert!(out.is_empty());
    assert_eq!(rig.deadline(), Some(280));

    // `J` is on the other hand. Pressing it is not enough for `balanced`...
    let out = rig.press(J, 100);
    assert!(out.is_empty());

    // ...its release is: `F` becomes LGUI, then `J` is replayed as a tap.
    let out = rig.release(J, 150);
    assert_eq!(
        out.reports.as_slice(),
        [kb(GUI, &[]), kb(GUI, &[KeyCode::J]), kb(GUI, &[])]
    );
    assert_eq!(rig.deadline(), None);

    let out = rig.release(F, 200);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
    assert!(rig.engine.is_idle());
}

#[test]
fn opposite_hand_plain_key_resolves_balanced_hold() {
    let mut rig = Rig::corne();
    let _ = rig.press(F, 0);
    assert!(rig.press(K, 100).is_empty());

    let out = rig.release(K, 140);
    assert_eq!(
        out.reports.as_slice(),
        [kb(GUI, &[]), kb(GUI, &[KeyCode::K]), kb(GUI, &[])]
    );
    let out = rig.release(F, 200);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
}

#[test]
fn right_hand_home_row_mod_mirrors_the_left() {
    let mut rig = Rig::corne();
    let _ = rig.press(J, 0);
    assert!(rig.press(F, 100).is_empty());

    let out = rig.release(F, 150);
    assert_eq!(
        out.reports.as_slice(),
        [kb(GUI, &[]), kb(GUI, &[KeyCode::F]), kb(GUI, &[])]
    );
    let out = rig.release(J, 200);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);

    // Same hand as `J`: `K` cannot turn it into a hold.
    let _ = rig.press(J, 1_000);
    let _ = rig.press(K, 1_100);
    let out = rig.release(K, 1_150);
    assert_eq!(
        out.reports.as_slice(),
        [
            kb(NONE, &[KeyCode::J]),
            kb(NONE, &[KeyCode::J, KeyCode::K]),
            kb(NONE, &[KeyCode::J]),
        ]
    );
}

#[test]
fn same_hand_key_is_blocked_by_the_hold_trigger_mask() {
    let mut rig = Rig::corne();

    let out = rig.press(F, 0);
    assert!(out.is_empty());
    let out = rig.press(A, 100);
    assert!(out.is_empty());

    // `A` is on the same hand as `F`, so `balanced` may not choose hold:
    // the pair types `f` then `a`.
    let out = rig.release(A, 150);
    assert_eq!(
        out.reports.as_slice(),
        [
            kb(NONE, &[KeyCode::F]),
            kb(NONE, &[KeyCode::F, KeyCode::A]),
            kb(NONE, &[KeyCode::F]),
        ]
    );
    assert_eq!(rig.deadline(), None);

    let out = rig.release(F, 200);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
    assert!(rig.engine.is_idle());
}

#[test]
fn hold_trigger_position_is_the_first_key_released() {
    let mut rig = Rig::corne();

    // Same-hand `A` goes down first but opposite-hand `K` comes up first:
    // with `hold_trigger_on_release` the released key decides, so hold.
    let _ = rig.press(F, 0);
    let _ = rig.press(A, 60);
    let _ = rig.press(K, 120);
    let out = rig.release(K, 180);
    assert_eq!(
        out.reports.as_slice(),
        [
            kb(GUI, &[]),
            kb(GUI, &[KeyCode::A]),
            kb(GUI, &[KeyCode::A, KeyCode::K]),
            kb(GUI, &[KeyCode::A]),
        ]
    );
}

#[test]
fn rolling_off_the_hold_tap_first_is_a_tap() {
    let mut rig = Rig::corne();

    let _ = rig.press(F, 0);
    assert!(rig.press(J, 100).is_empty());
    // `F` comes up before `J`: a roll, not a chord. `J` then follows `f`
    // within `require_prior_idle_ms`, so it is a tap as well.
    let out = rig.release(F, 130);
    assert_eq!(
        out.reports.as_slice(),
        [
            kb(NONE, &[KeyCode::F]),
            kb(NONE, &[KeyCode::F, KeyCode::J]),
            kb(NONE, &[KeyCode::J]),
        ]
    );
    let out = rig.release(J, 180);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
    assert!(rig.engine.is_idle());
}

#[test]
fn lone_tap_types_the_tap_key() {
    let mut rig = Rig::corne();
    assert!(rig.press(F, 0).is_empty());

    let out = rig.release(F, 120);
    assert_eq!(
        out.reports.as_slice(),
        [kb(NONE, &[KeyCode::F]), HidReport::EMPTY]
    );
    assert_eq!(rig.deadline(), None);
    assert!(rig.engine.is_idle());
}

#[test]
fn quick_tap_repeats_the_tap_key() {
    let mut rig = Rig::corne();

    // First tap: pressed at 0, released at 50.
    let _ = rig.press(F, 0);
    let out = rig.release(F, 50);
    assert_eq!(
        out.reports.as_slice(),
        [kb(NONE, &[KeyCode::F]), HidReport::EMPTY]
    );

    // Pressed again at 160: outside `require_prior_idle_ms` (150) but
    // inside `quick_tap_ms` (175), so it is `f` at once...
    let out = rig.press(F, 160);
    assert_eq!(out.reports.as_slice(), [kb(NONE, &[KeyCode::F])]);
    assert_eq!(rig.deadline(), None);

    // ...and stays `f` however long it is held, so the host repeats it.
    assert!(rig.tick(5_000).is_empty());
    assert_eq!(rig.engine.current_report(), kb(NONE, &[KeyCode::F]));

    let out = rig.release(F, 5_100);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
}

#[test]
fn quick_tap_only_applies_to_the_same_key_and_expires() {
    let mut rig = Rig::corne();

    // A tap of `F` does not make `J` a quick tap.
    let _ = rig.tap(F, 0);
    let out = rig.press(J, 160);
    assert!(out.reports.is_empty());
    assert_eq!(rig.deadline(), Some(160 + 280));
    let _ = rig.release(J, 200);

    // 175 ms after the press of the previous tap the window is over.
    let _ = rig.tap(F, 1_000);
    let out = rig.press(F, 1_175);
    assert!(out.reports.is_empty());
    assert_eq!(rig.deadline(), Some(1_175 + 280));
}

#[test]
fn tapping_term_expiry_is_a_hold() {
    let mut rig = Rig::corne();

    assert!(rig.press(F, 0).is_empty());
    assert_eq!(rig.deadline(), Some(280));
    assert!(rig.tick(279).is_empty());
    assert_eq!(rig.deadline(), Some(280));

    let out = rig.tick(280);
    assert_eq!(out.reports.as_slice(), [kb(GUI, &[])]);
    assert_eq!(rig.deadline(), None, "no more timers once decided");

    let out = rig.release(F, 400);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
    assert!(rig.engine.is_idle());
}

#[test]
fn tapping_term_is_honored_when_the_tick_is_late() {
    let mut rig = Rig::corne();
    let _ = rig.press(F, 0);

    // No tick at 280. A key event after the deadline still sees the hold.
    let out = rig.press(A, 300);
    assert_eq!(
        out.reports.as_slice(),
        [kb(GUI, &[]), kb(GUI, &[KeyCode::A])]
    );
}

#[test]
fn held_past_the_tapping_term_allows_a_same_hand_shortcut() {
    let mut rig = Rig::corne();
    let _ = rig.press(F, 0);
    let _ = rig.tick(280);

    // Once it is a hold, the mask no longer matters.
    let out = rig.press(A, 300);
    assert_eq!(out.reports.as_slice(), [kb(GUI, &[KeyCode::A])]);
}

#[test]
fn same_hand_key_held_through_the_tapping_term_becomes_a_hold() {
    let mut rig = Rig::corne();
    let _ = rig.press(F, 0);
    assert!(rig.press(A, 100).is_empty());

    // Neither key was released, so nothing interrupted the hold-tap.
    let out = rig.tick(280);
    assert_eq!(
        out.reports.as_slice(),
        [kb(GUI, &[]), kb(GUI, &[KeyCode::A])]
    );
}

#[test]
fn modifier_held_before_the_hold_tap_still_applies_to_its_tap() {
    let mut rig = Rig::corne();
    let _ = rig.press(LSHIFT, 0);
    let _ = rig.press(F, 300);

    // Shift comes up while `F` is undecided: the release is held back...
    let out = rig.release(LSHIFT, 350);
    assert!(out.reports.is_empty());

    // ...so the tap is typed shifted.
    let out = rig.release(F, 400);
    assert_eq!(
        out.reports.as_slice(),
        [
            kb(SHIFT, &[KeyCode::F]),
            kb(NONE, &[KeyCode::F]),
            HidReport::EMPTY,
        ]
    );
    assert!(rig.engine.is_idle());
}

#[test]
fn plain_key_held_before_the_hold_tap_is_released_at_once() {
    let mut rig = Rig::corne();
    let _ = rig.press(K, 0);
    let _ = rig.press(F, 300);

    // `K` was down before `F`: its release is not held back and does not
    // count as an interrupt.
    let out = rig.release(K, 350);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
    assert_eq!(rig.deadline(), Some(580), "still undecided");

    let out = rig.release(F, 400);
    assert_eq!(
        out.reports.as_slice(),
        [kb(NONE, &[KeyCode::F]), HidReport::EMPTY]
    );
}

#[test]
fn two_home_row_mods_held_together() {
    let mut rig = Rig::corne();
    rig.set_key(0, J, Action::hold_tap(1, KeyCode::RSHIFT, KeyCode::J));

    let _ = rig.press(F, 0);
    let out = rig.tick(280);
    assert_eq!(out.reports.as_slice(), [kb(GUI, &[])]);
    assert!(rig.press(J, 400).is_empty());
    assert_eq!(rig.deadline(), Some(680));

    let out = rig.tick(680);
    assert_eq!(out.reports.as_slice(), [kb(GUI | Modifiers::RSHIFT, &[])]);

    let out = rig.press(Q, 700);
    assert_eq!(
        out.reports.as_slice(),
        [kb(GUI | Modifiers::RSHIFT, &[KeyCode::Q])]
    );
}

#[test]
fn second_hold_tap_captured_behind_the_first_keeps_its_own_timing() {
    let mut rig = Rig::corne();

    // Both pressed before either decides. `F` times out at 280 and `J`,
    // pressed at 100, at 380.
    let _ = rig.press(F, 0);
    let _ = rig.press(J, 100);
    let out = rig.tick(280);
    assert_eq!(out.reports.as_slice(), [kb(GUI, &[])]);
    assert_eq!(rig.deadline(), Some(380));

    // `J` released before its own term: a tap under the held GUI.
    let out = rig.release(J, 300);
    assert_eq!(
        out.reports.as_slice(),
        [kb(GUI, &[KeyCode::J]), kb(GUI, &[])]
    );
    assert_eq!(rig.deadline(), None);
}

#[test]
fn hold_tap_with_hold_modifiers_holds_them_all() {
    let mut rig = Rig::corne();
    rig.set_key(
        0,
        F,
        Action::HoldTap {
            profile_id: 0,
            hold_code: KeyCode::LCTRL,
            hold_mods: SHIFT,
            tap_code: KeyCode::N9,
            tap_mods: SHIFT,
        },
    );

    let _ = rig.press(F, 0);
    let out = rig.tick(280);
    assert_eq!(out.reports.as_slice(), [kb(Modifiers::LCTRL | SHIFT, &[])]);
    let _ = rig.release(F, 300);

    // The tap side sends its chord like any chorded key.
    let _ = rig.press(F, 1_000);
    let out = rig.release(F, 1_050);
    assert_eq!(
        out.reports.as_slice(),
        [kb(SHIFT, &[KeyCode::N9]), HidReport::EMPTY]
    );
}

#[test]
fn hold_tap_with_unknown_profile_can_only_tap() {
    let mut rig = Rig::corne();
    // Written directly: `set_key` rejects the unknown profile.
    rig.config.layers[0][usize::from(Q)] = Action::hold_tap(99, KeyCode::LCTRL, KeyCode::Q);

    let out = rig.press(Q, 0);
    assert_eq!(out.reports.as_slice(), [kb(NONE, &[KeyCode::Q])]);
    assert_eq!(rig.deadline(), None);
}

// ---------------------------------------------------------------------
// Hold-tap flavors and positional variants
// ---------------------------------------------------------------------

/// A rig whose `Q` is a hold-tap (LCTRL / Q) using [`TEST_PROFILE`].
fn flavor_rig(profile: HoldTapProfile) -> Rig {
    let mut rig = Rig::corne();
    rig.set_test_profile(profile);
    rig.set_key(
        0,
        Q,
        Action::hold_tap(TEST_PROFILE, KeyCode::LCTRL, KeyCode::Q),
    );
    rig
}

const CTRL: Modifiers = Modifiers::LCTRL;

#[test]
fn hold_preferred_holds_on_another_key_press() {
    let mut rig = flavor_rig(plain_profile(HoldTapFlavor::HoldPreferred));
    let _ = rig.press(Q, 0);

    let out = rig.press(W, 50);
    assert_eq!(
        out.reports.as_slice(),
        [kb(CTRL, &[]), kb(CTRL, &[KeyCode::W])]
    );
}

#[test]
fn balanced_holds_on_another_key_press_and_release() {
    let mut rig = flavor_rig(plain_profile(HoldTapFlavor::Balanced));
    let _ = rig.press(Q, 0);
    assert!(rig.press(W, 50).is_empty());

    let out = rig.release(W, 90);
    assert_eq!(
        out.reports.as_slice(),
        [kb(CTRL, &[]), kb(CTRL, &[KeyCode::W]), kb(CTRL, &[])]
    );
}

#[test]
fn tap_preferred_only_holds_after_the_tapping_term() {
    let mut rig = flavor_rig(plain_profile(HoldTapFlavor::TapPreferred));

    // Another key pressed and released does not decide anything...
    let _ = rig.press(Q, 0);
    assert!(rig.press(W, 50).is_empty());
    assert!(rig.release(W, 90).is_empty());
    // ...so releasing the hold-tap inside the term types everything.
    let out = rig.release(Q, 150);
    assert_eq!(
        out.reports.as_slice(),
        [
            kb(NONE, &[KeyCode::Q]),
            kb(NONE, &[KeyCode::Q, KeyCode::W]),
            kb(NONE, &[KeyCode::Q]),
            HidReport::EMPTY,
        ]
    );

    // Past the term it is a hold.
    let _ = rig.press(Q, 1_000);
    assert!(rig.press(W, 1_050).is_empty());
    let out = rig.tick(1_200);
    assert_eq!(
        out.reports.as_slice(),
        [kb(CTRL, &[]), kb(CTRL, &[KeyCode::W])]
    );
}

#[test]
fn positional_rule_on_press_decides_with_the_first_key_pressed() {
    let profile = HoldTapProfile {
        hold_trigger_mask: mask(&[U, I, O]),
        ..plain_profile(HoldTapFlavor::HoldPreferred)
    };

    // In the mask: hold as soon as the key goes down.
    let mut rig = flavor_rig(profile);
    let _ = rig.press(Q, 0);
    let out = rig.press(U, 50);
    assert_eq!(
        out.reports.as_slice(),
        [kb(CTRL, &[]), kb(CTRL, &[KeyCode::U])]
    );

    // Not in the mask: tap as soon as the key goes down.
    let mut rig = flavor_rig(profile);
    let _ = rig.press(Q, 0);
    let out = rig.press(W, 50);
    assert_eq!(
        out.reports.as_slice(),
        [kb(NONE, &[KeyCode::Q]), kb(NONE, &[KeyCode::Q, KeyCode::W])]
    );
}

#[test]
fn positional_rule_on_press_with_balanced_uses_the_first_key_pressed() {
    let profile = HoldTapProfile {
        hold_trigger_mask: mask(&[U, I, O]),
        ..plain_profile(HoldTapFlavor::Balanced)
    };
    let mut rig = flavor_rig(profile);

    // `W` (not in the mask) goes down first, `U` (in the mask) is released
    // first. On-press evaluation looks at `W`: tap.
    let _ = rig.press(Q, 0);
    let _ = rig.press(W, 40);
    let _ = rig.press(U, 80);
    let out = rig.release(U, 120);
    assert_eq!(
        out.reports.as_slice(),
        [
            kb(NONE, &[KeyCode::Q]),
            kb(NONE, &[KeyCode::Q, KeyCode::W]),
            kb(NONE, &[KeyCode::Q, KeyCode::W, KeyCode::U]),
            kb(NONE, &[KeyCode::Q, KeyCode::W]),
        ]
    );
}

#[test]
fn positional_rule_on_press_also_overrides_the_tapping_term() {
    for flavor in [HoldTapFlavor::Balanced, HoldTapFlavor::TapPreferred] {
        let profile = HoldTapProfile {
            hold_trigger_mask: mask(&[U, I, O]),
            ..plain_profile(flavor)
        };

        // A same-hand key went down inside the term: even holding both keys
        // through the term is a tap.
        let mut rig = flavor_rig(profile);
        let _ = rig.press(Q, 0);
        assert!(rig.press(W, 50).is_empty());
        assert_eq!(rig.deadline(), Some(200));
        let out = rig.tick(200);
        assert_eq!(
            out.reports.as_slice(),
            [kb(NONE, &[KeyCode::Q]), kb(NONE, &[KeyCode::Q, KeyCode::W])],
            "{flavor:?}"
        );
        assert_eq!(rig.deadline(), None);

        // The same when the timer is only noticed at the next key event.
        let mut rig = flavor_rig(profile);
        let _ = rig.press(Q, 0);
        let _ = rig.press(W, 50);
        let out = rig.release(W, 250);
        assert_eq!(
            out.reports.as_slice(),
            [
                kb(NONE, &[KeyCode::Q]),
                kb(NONE, &[KeyCode::Q, KeyCode::W]),
                kb(NONE, &[KeyCode::Q]),
            ],
            "{flavor:?}"
        );

        // An opposite-hand key held through the term is a hold.
        let mut rig = flavor_rig(profile);
        let _ = rig.press(Q, 0);
        assert!(rig.press(U, 50).is_empty());
        let out = rig.tick(200);
        assert_eq!(
            out.reports.as_slice(),
            [kb(CTRL, &[]), kb(CTRL, &[KeyCode::U])],
            "{flavor:?}"
        );

        // Held alone past the term it is a hold, whatever comes next.
        let mut rig = flavor_rig(profile);
        let _ = rig.press(Q, 0);
        let out = rig.tick(200);
        assert_eq!(out.reports.as_slice(), [kb(CTRL, &[])]);
        let out = rig.press(W, 220);
        assert_eq!(out.reports.as_slice(), [kb(CTRL, &[KeyCode::W])]);
    }
}

#[test]
fn positional_rule_on_release_overrides_the_tapping_term_once_a_key_was_released() {
    // TapPreferred never decides on an interrupt, so the first release is
    // only remembered until the term runs out.
    let profile = HoldTapProfile {
        hold_trigger_mask: mask(&[U, I, O]),
        hold_trigger_on_release: true,
        ..plain_profile(HoldTapFlavor::TapPreferred)
    };

    // Same-hand key pressed and released inside the term: tap.
    let mut rig = flavor_rig(profile);
    let _ = rig.press(Q, 0);
    assert!(rig.press(W, 50).is_empty());
    assert!(rig.release(W, 90).is_empty());
    let out = rig.tick(200);
    assert_eq!(
        out.reports.as_slice(),
        [
            kb(NONE, &[KeyCode::Q]),
            kb(NONE, &[KeyCode::Q, KeyCode::W]),
            kb(NONE, &[KeyCode::Q]),
        ]
    );

    // Opposite-hand key pressed and released inside the term: hold.
    let mut rig = flavor_rig(profile);
    let _ = rig.press(Q, 0);
    assert!(rig.press(U, 50).is_empty());
    assert!(rig.release(U, 90).is_empty());
    let out = rig.tick(200);
    assert_eq!(
        out.reports.as_slice(),
        [kb(CTRL, &[]), kb(CTRL, &[KeyCode::U]), kb(CTRL, &[])]
    );

    // Same-hand key still down when the term runs out: nothing was
    // released, so it is a hold.
    let mut rig = flavor_rig(profile);
    let _ = rig.press(Q, 0);
    assert!(rig.press(W, 50).is_empty());
    let out = rig.tick(200);
    assert_eq!(
        out.reports.as_slice(),
        [kb(CTRL, &[]), kb(CTRL, &[KeyCode::W])]
    );
}

#[test]
fn hold_preferred_with_on_release_waits_for_the_first_release() {
    let profile = HoldTapProfile {
        hold_trigger_mask: mask(&[U, I, O]),
        hold_trigger_on_release: true,
        ..plain_profile(HoldTapFlavor::HoldPreferred)
    };

    let mut rig = flavor_rig(profile);
    let _ = rig.press(Q, 0);
    assert!(rig.press(U, 50).is_empty(), "position not known yet");
    let out = rig.release(U, 90);
    assert_eq!(
        out.reports.as_slice(),
        [kb(CTRL, &[]), kb(CTRL, &[KeyCode::U]), kb(CTRL, &[])]
    );

    let mut rig = flavor_rig(profile);
    let _ = rig.press(Q, 0);
    assert!(rig.press(W, 50).is_empty());
    let out = rig.release(W, 90);
    assert_eq!(
        out.reports.as_slice(),
        [
            kb(NONE, &[KeyCode::Q]),
            kb(NONE, &[KeyCode::Q, KeyCode::W]),
            kb(NONE, &[KeyCode::Q]),
        ]
    );
}

#[test]
fn layer_tap_holds_a_layer_or_taps_a_key() {
    let mut rig = Rig::corne();
    rig.set_test_profile(plain_profile(HoldTapFlavor::Balanced));
    rig.set_key(0, SPACE, Action::layer_tap(TEST_PROFILE, 1, KeyCode::SPACE));

    // Hold: the key typed during the decision lands on the nav layer.
    let _ = rig.press(SPACE, 0);
    assert!(rig.press(NAV_MINUS, 50).is_empty());
    let out = rig.release(NAV_MINUS, 90);
    assert_eq!(
        out.reports.as_slice(),
        [kb(NONE, &[KeyCode::MINUS]), HidReport::EMPTY]
    );
    assert_eq!(out.active_layer_mask, 0b011);
    let out = rig.release(SPACE, 150);
    assert!(out.reports.is_empty());
    assert_eq!(out.active_layer_mask, 0b001);

    // Hold by timeout.
    let _ = rig.press(SPACE, 1_000);
    let out = rig.tick(1_200);
    assert!(out.reports.is_empty());
    assert_eq!(out.active_layer_mask, 0b011);
    let _ = rig.release(SPACE, 1_300);

    // Tap.
    let _ = rig.press(SPACE, 2_000);
    let out = rig.release(SPACE, 2_080);
    assert_eq!(
        out.reports.as_slice(),
        [kb(NONE, &[KeyCode::SPACE]), HidReport::EMPTY]
    );
    assert_eq!(out.active_layer_mask, 0b001);
    assert!(rig.engine.is_idle());
}

#[test]
fn full_capture_buffer_forces_a_hold() {
    let profile = HoldTapProfile {
        tapping_term_ms: 10_000,
        ..plain_profile(HoldTapFlavor::TapPreferred)
    };
    let mut rig = flavor_rig(profile);
    let _ = rig.press(Q, 0);

    // Eight full key strokes fill the buffer without deciding anything.
    let typed = [W, E, R, T, Y, U, I, O];
    assert_eq!(typed.len() * 2, MAX_CAPTURED_EVENTS);
    for (n, key) in typed.iter().enumerate() {
        let at = 10 + n as u64 * 20;
        assert!(rig.press(*key, at).is_empty());
        assert!(rig.release(*key, at + 10).is_empty());
    }

    // One more event does not fit: the hold-tap becomes a hold and
    // everything typed so far is replayed under it, in order.
    let out = rig.press(A, 500);
    assert_eq!(out.reports.len(), 1 + MAX_CAPTURED_EVENTS + 1);
    assert_eq!(out.reports[0], kb(CTRL, &[]));
    for (n, code) in [
        KeyCode::W,
        KeyCode::E,
        KeyCode::R,
        KeyCode::T,
        KeyCode::Y,
        KeyCode::U,
        KeyCode::I,
        KeyCode::O,
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(out.reports[1 + n * 2], kb(CTRL, &[code]));
        assert_eq!(out.reports[2 + n * 2], kb(CTRL, &[]));
    }
    assert_eq!(out.last_report(), Some(&kb(CTRL, &[KeyCode::A])));

    let _ = rig.release(A, 520);
    let out = rig.release(Q, 540);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
    assert!(rig.engine.is_idle());
}

// ---------------------------------------------------------------------
// Combos
// ---------------------------------------------------------------------

const COMBO_ACTION: Action = Action::key(KeyCode::CAPS_LOCK);
const CAPS: HidReport = HidReport {
    keys: [0x39, 0, 0, 0, 0, 0],
    ..HidReport::EMPTY
};

#[test]
fn combo_fires_when_all_keys_are_pressed_in_time() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], COMBO_ACTION);

    // The first key is held back until the combo is decided.
    let out = rig.press(Q, 0);
    assert!(out.is_empty());
    assert_eq!(rig.deadline(), Some(50));

    let out = rig.press(W, 20);
    assert_eq!(out.reports.as_slice(), [CAPS]);
    assert_eq!(rig.deadline(), None);

    // The first release releases the combo; the second does nothing.
    let out = rig.release(Q, 100);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
    let out = rig.release(W, 120);
    assert!(out.is_empty());
    assert!(rig.engine.is_idle());
}

#[test]
fn combo_keys_may_be_pressed_in_any_order() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W, E], COMBO_ACTION);

    assert!(rig.press(E, 0).is_empty());
    assert!(rig.press(Q, 10).is_empty());
    let out = rig.press(W, 49);
    assert_eq!(out.reports.as_slice(), [CAPS]);
}

#[test]
fn combo_timeout_passes_the_key_through() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], COMBO_ACTION);

    assert!(rig.press(Q, 0).is_empty());
    assert!(rig.tick(49).is_empty());
    let out = rig.tick(50);
    assert_eq!(out.reports.as_slice(), [kb(NONE, &[KeyCode::Q])]);
    assert_eq!(rig.deadline(), None);

    // `W` now starts its own attempt and times out as well.
    assert!(rig.press(W, 60).is_empty());
    assert_eq!(rig.deadline(), Some(110));
    let out = rig.tick(110);
    assert_eq!(
        out.reports.as_slice(),
        [kb(NONE, &[KeyCode::Q, KeyCode::W])]
    );
}

#[test]
fn late_second_key_does_not_fire_the_combo() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], COMBO_ACTION);
    let _ = rig.press(Q, 0);

    // Exactly at the timeout is too late, even without a tick in between.
    let out = rig.press(W, 50);
    assert_eq!(out.reports.as_slice(), [kb(NONE, &[KeyCode::Q])]);
    assert_eq!(rig.deadline(), Some(100));
    let out = rig.tick(100);
    assert_eq!(
        out.reports.as_slice(),
        [kb(NONE, &[KeyCode::Q, KeyCode::W])]
    );
}

#[test]
fn unrelated_key_flushes_buffered_presses_in_order() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W, E], COMBO_ACTION);

    assert!(rig.press(Q, 0).is_empty());
    assert!(rig.press(W, 10).is_empty());
    // `R` belongs to no combo: the attempt is over. `Q` passes through,
    // `W` cannot start the combo alone in time and follows, then `R`.
    let out = rig.press(R, 20);
    assert_eq!(
        out.reports.as_slice(),
        [
            kb(NONE, &[KeyCode::Q]),
            kb(NONE, &[KeyCode::Q, KeyCode::W]),
            kb(NONE, &[KeyCode::Q, KeyCode::W, KeyCode::R]),
        ]
    );
    assert_eq!(rig.deadline(), None);
}

#[test]
fn releasing_a_buffered_key_types_it() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], COMBO_ACTION);

    assert!(rig.press(Q, 0).is_empty());
    let out = rig.release(Q, 30);
    assert_eq!(
        out.reports.as_slice(),
        [kb(NONE, &[KeyCode::Q]), HidReport::EMPTY]
    );
    assert_eq!(rig.deadline(), None);
    assert!(rig.engine.is_idle());
}

#[test]
fn key_outside_every_combo_is_not_delayed() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], COMBO_ACTION);

    let out = rig.press(E, 0);
    assert_eq!(out.reports.as_slice(), [kb(NONE, &[KeyCode::E])]);
    assert_eq!(rig.deadline(), None);
}

#[test]
fn disabled_combo_never_delays_or_fires() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], COMBO_ACTION);
    rig.config.combos[0].enabled = false;

    let out = rig.press(Q, 0);
    assert_eq!(out.reports.as_slice(), [kb(NONE, &[KeyCode::Q])]);
    let out = rig.press(W, 10);
    assert_eq!(
        out.reports.as_slice(),
        [kb(NONE, &[KeyCode::Q, KeyCode::W])]
    );
}

#[test]
fn combo_only_applies_on_its_layers() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], COMBO_ACTION);
    rig.config.combos[0].layer_mask = 0b010;

    // Base layer: not a combo key, so no delay.
    let out = rig.press(Q, 0);
    assert_eq!(out.reports.as_slice(), [kb(NONE, &[KeyCode::Q])]);
    let _ = rig.release(Q, 20);

    // Nav layer is the highest active layer: the combo applies.
    let _ = rig.press(MO_NAV, 100);
    assert!(rig.press(Q, 200).is_empty());
    let out = rig.press(W, 210);
    assert_eq!(out.reports.as_slice(), [CAPS]);
}

#[test]
fn shorter_combo_waits_for_a_longer_one_sharing_its_keys() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], COMBO_ACTION);
    rig.set_combo(1, &[Q, W, E], Action::key(KeyCode::ESC));

    // `Q + W` is complete but `Q + W + E` is still possible.
    assert!(rig.press(Q, 0).is_empty());
    assert!(rig.press(W, 10).is_empty());
    assert_eq!(rig.deadline(), Some(50));
    // At the timeout the shorter combo fires.
    let out = rig.tick(50);
    assert_eq!(out.reports.as_slice(), [CAPS]);
    let _ = rig.release(Q, 100);
    let _ = rig.release(W, 110);
    assert!(rig.engine.is_idle());

    // All three in time: the longer combo fires.
    let _ = rig.press(Q, 1_000);
    let _ = rig.press(W, 1_010);
    let out = rig.press(E, 1_020);
    assert_eq!(out.reports.as_slice(), [kb(NONE, &[KeyCode::ESC])]);
    let _ = rig.release(E, 1_100);
    let _ = rig.release(W, 1_110);
    let _ = rig.release(Q, 1_120);
    assert!(rig.engine.is_idle());

    // A key outside both ends the wait: the shorter combo fires first.
    let _ = rig.press(Q, 2_000);
    let _ = rig.press(W, 2_010);
    let out = rig.press(R, 2_020);
    assert_eq!(
        out.reports.as_slice(),
        [
            CAPS,
            HidReport {
                keys: [0x39, 0x15, 0, 0, 0, 0],
                ..HidReport::EMPTY
            }
        ]
    );
}

#[test]
fn shorter_combo_fires_as_soon_as_the_longer_one_times_out() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], COMBO_ACTION);
    rig.set_combo(1, &[Q, W, E], Action::key(KeyCode::ESC));
    rig.config.combos[0].timeout_ms = 80;
    rig.config.combos[1].timeout_ms = 40;

    let _ = rig.press(Q, 0);
    let _ = rig.press(W, 10);
    assert_eq!(rig.deadline(), Some(40));
    let out = rig.tick(40);
    assert_eq!(out.reports.as_slice(), [CAPS]);
    assert_eq!(rig.deadline(), None);
}

#[test]
fn combo_key_pressed_again_while_the_combo_is_held_is_a_plain_key() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], COMBO_ACTION);
    let _ = rig.press(Q, 0);
    let _ = rig.press(W, 10);

    // `Q` up releases the combo; `W` is still down.
    let out = rig.release(Q, 100);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
    // `Q` again: the combo cannot fire a second time, so it is just `q`.
    let out = rig.press(Q, 200);
    assert_eq!(out.reports.as_slice(), [kb(NONE, &[KeyCode::Q])]);
    let out = rig.release(Q, 250);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
    assert!(rig.release(W, 300).is_empty());
    assert!(rig.engine.is_idle());
}

#[test]
fn combo_can_hold_a_layer() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[SPACE, 39], Action::MomentaryLayer(2));

    let _ = rig.press(SPACE, 0);
    let out = rig.press(39, 15);
    assert!(out.reports.is_empty());
    assert_eq!(out.active_layer_mask, 0b101);
    assert_eq!(rig.tap(Q, 100)[0], kb(NONE, &[KeyCode::N1]));

    let out = rig.release(39, 200);
    assert_eq!(out.active_layer_mask, 0b001);
    assert!(rig.release(SPACE, 220).is_empty());
}

#[test]
fn combo_key_that_is_a_hold_tap_keeps_its_press_time() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[F, G], COMBO_ACTION);

    // `F` waits for the combo, then starts its hold-tap decision from the
    // moment it was physically pressed.
    assert!(rig.press(F, 0).is_empty());
    assert_eq!(rig.deadline(), Some(50));
    assert!(rig.tick(50).is_empty());
    assert_eq!(rig.deadline(), Some(280));
    let out = rig.tick(280);
    assert_eq!(out.reports.as_slice(), [kb(GUI, &[])]);

    let _ = rig.release(F, 300);
    assert!(rig.engine.is_idle());

    // And the combo itself still works.
    let _ = rig.press(G, 1_000);
    let out = rig.press(F, 1_020);
    assert_eq!(out.reports.as_slice(), [CAPS]);
}

#[test]
fn combo_action_can_be_a_hold_tap() {
    let mut rig = Rig::corne();
    rig.set_test_profile(plain_profile(HoldTapFlavor::Balanced));
    rig.set_combo(
        0,
        &[Q, W],
        Action::hold_tap(TEST_PROFILE, KeyCode::LCTRL, KeyCode::ESC),
    );

    // Tap.
    let _ = rig.press(Q, 0);
    assert!(rig.press(W, 10).is_empty());
    assert_eq!(rig.deadline(), Some(200), "timed from the first key");
    let out = rig.release(W, 60);
    assert_eq!(
        out.reports.as_slice(),
        [kb(NONE, &[KeyCode::ESC]), HidReport::EMPTY]
    );
    let _ = rig.release(Q, 70);
    assert!(rig.engine.is_idle());

    // Hold.
    let _ = rig.press(Q, 1_000);
    let _ = rig.press(W, 1_010);
    let out = rig.tick(1_200);
    assert_eq!(out.reports.as_slice(), [kb(CTRL, &[])]);
    let out = rig.press(E, 1_300);
    assert_eq!(out.reports.as_slice(), [kb(CTRL, &[KeyCode::E])]);
}

#[test]
fn modifier_release_does_not_overtake_a_buffered_key() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], COMBO_ACTION);
    let _ = rig.press(LSHIFT, 0);

    assert!(rig.press(Q, 300).is_empty());
    // Shift is released while `Q` is still buffered: `Q` goes out first,
    // shifted, as it was typed.
    let out = rig.release(LSHIFT, 320);
    assert_eq!(
        out.reports.as_slice(),
        [kb(SHIFT, &[KeyCode::Q]), kb(NONE, &[KeyCode::Q])]
    );
    assert_eq!(rig.deadline(), None);
}

#[test]
fn layer_release_does_not_overtake_a_buffered_key() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], COMBO_ACTION);
    let _ = rig.press(MO_NUM, 0);

    assert!(rig.press(Q, 300).is_empty());
    let out = rig.release(MO_NUM, 320);
    assert_eq!(out.reports.as_slice(), [kb(NONE, &[KeyCode::N1])]);
    assert_eq!(out.active_layer_mask, 0b001);
}

#[test]
fn more_simultaneous_combos_than_slots_fall_back_to_plain_keys() {
    let mut rig = Rig::corne();
    let pairs = [[Q, W], [E, R], [T, Y], [U, I], [O, 10]];
    for (id, pair) in pairs.iter().enumerate() {
        rig.set_combo(
            id as u8,
            pair,
            Action::key(KeyCode::keyboard(0x3A + id as u8)),
        );
    }

    for (n, pair) in pairs.iter().enumerate() {
        let at = n as u64 * 100;
        let _ = rig.press(pair[0], at);
        let _ = rig.press(pair[1], at + 10);
    }
    // Four combos (F1..F4) are held; the fifth pair typed `o` and `p`.
    assert_eq!(
        rig.engine.current_report(),
        kb(
            NONE,
            &[
                KeyCode::F1,
                KeyCode::F2,
                KeyCode::F3,
                KeyCode::F4,
                KeyCode::O,
                KeyCode::P
            ]
        )
    );

    for (n, pair) in pairs.iter().enumerate() {
        let at = 1_000 + n as u64 * 100;
        let _ = rig.release(pair[0], at);
        let _ = rig.release(pair[1], at + 10);
    }
    assert!(rig.engine.is_idle());
}

// ---------------------------------------------------------------------
// Engine housekeeping
// ---------------------------------------------------------------------

#[test]
fn duplicate_and_unknown_events_are_ignored() {
    let mut rig = Rig::corne();

    assert!(rig.release(Q, 0).is_empty(), "release without a press");
    let _ = rig.press(Q, 10);
    assert!(rig.press(Q, 20).is_empty(), "second press");

    // Positions the board does not have.
    for key in [42, 63, 64, 200, 255] {
        assert!(rig.press(key, 30).is_empty());
        assert!(rig.release(key, 40).is_empty());
    }
    assert_eq!(rig.engine.pressed_keys(), 1 << Q);

    let out = rig.release(Q, 50);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
}

#[test]
fn engine_is_tickless_when_nothing_is_undecided() {
    let mut rig = Rig::corne();
    assert_eq!(rig.deadline(), None);
    assert!(rig.tick(1_000_000).is_empty());

    let _ = rig.press(Q, 0);
    let _ = rig.press(MO_NAV, 10);
    let _ = rig.press(LSHIFT, 20);
    assert_eq!(rig.deadline(), None, "held keys need no timer");
}

#[test]
fn reset_releases_everything() {
    let mut rig = Rig::corne();
    rig.set_key(0, W, Action::ToggleLayer(2));
    let _ = rig.press(Q, 0);
    let _ = rig.tap(W, 10);
    let _ = rig.press(F, 100);
    assert!(!rig.engine.is_idle());

    let out = rig.engine.reset();
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
    assert_eq!(out.active_layer_mask, 0b001);
    assert!(rig.engine.is_idle());
    assert_eq!(rig.engine.active_layer_mask(), 0b001);
    assert_eq!(rig.engine.pressed_keys(), 0);
    assert_eq!(rig.deadline(), None);

    // Nothing to release the second time.
    assert!(rig.engine.reset().is_empty());
}

#[test]
fn identical_input_gives_identical_output() {
    let script: [(u8, bool, u64); 12] = [
        (F, true, 0),
        (J, true, 90),
        (J, false, 140),
        (MO_NAV, true, 200),
        (NAV_LPAR, true, 260),
        (F, false, 300),
        (NAV_LPAR, false, 320),
        (MO_NAV, false, 400),
        (D, true, 500),
        (F, true, 540),
        (D, false, 560),
        (F, false, 600),
    ];
    let run = || {
        let mut rig = Rig::corne();
        let mut all = Vec::new();
        for (key, pressed, at) in script {
            let out = rig.engine.handle_key_event(key, pressed, at, &rig.config);
            all.push(out);
        }
        assert!(rig.engine.is_idle());
        all
    };
    assert_eq!(run(), run());
}

#[test]
fn every_factory_key_presses_and_releases_cleanly() {
    // Tap every key of every factory layer, slowly enough that no timing
    // rule links two taps. The engine must end up idle each time.
    for layer_key in [None, Some(MO_NAV), Some(MO_NUM)] {
        let mut rig = Rig::corne();
        let mut now = 0;
        if let Some(layer_key) = layer_key {
            let _ = rig.press(layer_key, now);
        }
        for key in 0..rig.config.key_count {
            if Some(key) == layer_key {
                continue;
            }
            now += 1_000;
            let _ = rig.press(key, now);
            let _ = rig.release(key, now + 40);
            assert_eq!(rig.deadline(), None, "key {key}");
            assert!(rig.engine.current_report().is_empty(), "key {key}");
        }
        if let Some(layer_key) = layer_key {
            let _ = rig.release(layer_key, now + 1_000);
        }
        assert!(rig.engine.is_idle());
    }
}

/// Small deterministic generator (xorshift64*), so the stress test needs no
/// dependency and always replays the same sequences.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

#[test]
fn random_typing_never_leaves_a_key_stuck() {
    let mut rig = Rig::corne();
    // Combos that overlap each other and the home-row mods, a layer-tap
    // thumb and a hold-tap combo action.
    rig.set_test_profile(plain_profile(HoldTapFlavor::Balanced));
    rig.set_key(0, SPACE, Action::layer_tap(TEST_PROFILE, 2, KeyCode::SPACE));
    rig.set_combo(0, &[Q, W], COMBO_ACTION);
    rig.set_combo(1, &[Q, W, E], Action::key(KeyCode::ESC));
    rig.set_combo(2, &[F, J], Action::MomentaryLayer(1));
    rig.set_combo(
        3,
        &[D, F],
        Action::hold_tap(TEST_PROFILE, KeyCode::LALT, KeyCode::TAB),
    );
    let keys = [Q, W, E, R, LSHIFT, A, D, F, G, J, K, MO_NUM, SPACE, MO_NAV];

    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut now = 0;
    for round in 0..400 {
        // A burst of random presses and releases with human and inhuman
        // gaps, interleaved with ticks at the reported deadlines.
        for _ in 0..rng.below(40) {
            now += [0, 1, 7, 25, 60, 140, 200, 320][rng.below(8) as usize];
            while let Some(deadline) = rig.deadline().filter(|deadline| *deadline <= now) {
                let _ = rig.tick(deadline);
                assert!(
                    rig.deadline().is_none_or(|next| next > deadline),
                    "round {round}: a tick at the deadline must clear it"
                );
            }
            let key = keys[rng.below(keys.len() as u64) as usize];
            let pressed = rig.engine.pressed_keys() >> key & 1 == 0;
            let out = rig.engine.handle_key_event(key, pressed, now, &rig.config);
            assert_eq!(out.active_layer_mask, rig.engine.active_layer_mask());
            if let Some(last) = out.last_report() {
                assert_eq!(*last, rig.engine.current_report());
            }
            for pair in out.reports.windows(2) {
                assert_ne!(pair[0], pair[1], "round {round}: duplicate report");
            }
        }

        // Let go of everything and run the timers out.
        for key in keys {
            if rig.engine.pressed_keys() >> key & 1 == 1 {
                now += rng.below(30);
                let _ = rig.release(key, now);
            }
        }
        while let Some(deadline) = rig.deadline() {
            now = now.max(deadline);
            let _ = rig.tick(now);
        }
        assert!(rig.engine.is_idle(), "round {round}: engine not idle");
        assert!(rig.engine.current_report().is_empty(), "round {round}");
        assert_eq!(rig.engine.active_layer_mask(), 0b001, "round {round}");
        assert_eq!(rig.engine.pressed_keys(), 0);
        now += 1_000;
    }
}

// ---------------------------------------------------------------------
// Event order across the combo and hold-tap buffers
// ---------------------------------------------------------------------

/// Plays `(time, key, pressed)` events, ticking at every deadline on the
/// way like the firmware does, and returns every report in order. The
/// engine must end idle with nothing held.
fn play(rig: &mut Rig, script: &[(u64, u8, bool)]) -> Vec<HidReport> {
    let mut reports = Vec::new();
    for &(at, key, pressed) in script {
        while let Some(deadline) = rig.deadline().filter(|deadline| *deadline <= at) {
            reports.extend(rig.tick(deadline).reports);
        }
        let out = rig.engine.handle_key_event(key, pressed, at, &rig.config);
        reports.extend(out.reports);
    }
    while let Some(deadline) = rig.deadline() {
        reports.extend(rig.tick(deadline).reports);
    }
    assert!(rig.engine.is_idle(), "engine not idle");
    assert!(rig.engine.current_report().is_empty());
    assert_eq!(rig.engine.active_layer_mask(), 0b001);
    reports
}

/// Usages that go down in `reports`, each with the modifiers sent along.
fn key_downs(reports: &[HidReport]) -> Vec<(u8, u8)> {
    let mut previous = HidReport::EMPTY;
    let mut downs = Vec::new();
    for report in reports {
        for usage in report.keys {
            if usage != 0 && !previous.keys.contains(&usage) {
                downs.push((report.modifiers, usage));
            }
        }
        previous = *report;
    }
    downs
}

fn down(mods: Modifiers, code: KeyCode) -> (u8, u8) {
    (mods.bits(), code.hid_usage().unwrap())
}

#[test]
fn layer_release_does_not_overtake_a_press_behind_a_hold_tap() {
    // Num is released while `Q` waits behind the undecided `J`: `Q` was
    // pressed on the num layer, so it is `1`.
    let mut rig = Rig::corne();
    let reports = play(
        &mut rig,
        &[
            (0, MO_NUM, true),
            (10, J, true),
            (20, Q, true),
            (35, MO_NUM, false),
            (45, Q, false),
            (50, J, false),
        ],
    );
    assert_eq!(key_downs(&reports), [down(GUI, KeyCode::N1)]);
}

#[test]
fn layer_release_behind_a_hold_tap_keeps_its_place_until_the_tapping_term() {
    let mut rig = Rig::corne();
    let _ = rig.press(MO_NUM, 0);
    let _ = rig.press(J, 10);
    let _ = rig.press(Q, 20);
    let out = rig.release(MO_NUM, 35);
    assert!(out.reports.is_empty());
    assert_eq!(
        out.active_layer_mask, 0b101,
        "the layer stays until replayed"
    );

    // `J` times out as a hold (no key released yet); `Q` then replays on
    // the num layer before the layer goes.
    let out = rig.tick(290);
    assert_eq!(
        out.reports.as_slice(),
        [kb(GUI, &[]), kb(GUI, &[KeyCode::N1])]
    );
    assert_eq!(out.active_layer_mask, 0b001);
    let _ = rig.release(Q, 300);
    let _ = rig.release(J, 310);
    assert!(rig.engine.is_idle());
}

#[test]
fn layer_release_behind_a_hold_tap_survives_a_full_buffer() {
    let profile = HoldTapProfile {
        tapping_term_ms: 10_000,
        ..plain_profile(HoldTapFlavor::TapPreferred)
    };
    let mut rig = flavor_rig(profile);
    rig.set_key(
        2,
        Q,
        Action::hold_tap(TEST_PROFILE, KeyCode::LCTRL, KeyCode::Q),
    );
    let _ = rig.press(MO_NUM, 0);
    let _ = rig.press(Q, 10);
    // `W` on the num layer is `2`, then the layer goes.
    let mut reports = rig.tap(W, 20);
    reports.extend(rig.release(MO_NUM, 60).reports);
    // Fill the rest of the buffer with letters; the next event forces the
    // hold and everything drains in order.
    let mut at = 100;
    for key in [E, R, T, Y, U, I, O] {
        reports.extend(rig.tap(key, at));
        at += 40;
    }
    reports.extend(rig.press(A, at).reports);
    reports.extend(rig.release(A, at + 10).reports);
    reports.extend(rig.release(Q, at + 20).reports);
    assert!(rig.engine.is_idle());
    assert_eq!(rig.engine.active_layer_mask(), 0b001);

    let downs = key_downs(&reports);
    assert_eq!(downs[0], down(CTRL, KeyCode::N2));
    assert_eq!(downs[1], down(CTRL, KeyCode::E));
    assert_eq!(downs.last(), Some(&down(CTRL, KeyCode::A)));
}

#[test]
fn reset_drops_a_layer_release_held_behind_a_hold_tap() {
    let mut rig = Rig::corne();
    let _ = rig.press(MO_NUM, 0);
    let _ = rig.press(J, 10);
    let _ = rig.press(Q, 20);
    let _ = rig.release(MO_NUM, 35);

    let out = rig.engine.reset();
    assert_eq!(out.active_layer_mask, 0b001);
    assert!(rig.engine.is_idle());
    assert_eq!(rig.deadline(), None);
    assert_eq!(rig.tap(Q, 1_000)[0], kb(NONE, &[KeyCode::Q]));
}

/// The thumb is a hold-preferred layer-tap to num, `Q` is pressed while it
/// is undecided and the thumb comes up first.
fn layer_tap_roll(with_combo: bool) -> Vec<HidReport> {
    let mut rig = Rig::corne();
    rig.set_key(0, SPACE, Action::layer_tap(2, 2, KeyCode::TAB));
    if with_combo {
        rig.set_combo(0, &[Q, W], Action::key(KeyCode::ESC));
    }
    play(
        &mut rig,
        &[
            (0, SPACE, true),
            (20, Q, true),
            (35, SPACE, false),
            (50, Q, false),
        ],
    )
}

#[test]
fn unused_combo_does_not_change_a_layer_tap_roll() {
    assert_eq!(key_downs(&layer_tap_roll(false)), [down(NONE, KeyCode::N1)]);
    assert_eq!(layer_tap_roll(true), layer_tap_roll(false));
}

#[test]
fn unused_combo_does_not_change_a_hold_tap_captured_behind_another() {
    // `D` undecided, `F` waiting behind it, `J` waiting for its combo; `F`
    // comes up after `J` went down, as it did physically.
    let home_row_mods = |rig: &mut Rig| {
        rig.set_key(0, D, Action::hold_tap(0, KeyCode::LCTRL, KeyCode::D));
        rig.set_key(0, F, Action::hold_tap(0, KeyCode::LSHIFT, KeyCode::F));
    };
    let script = [
        (0, D, true),
        (15, F, true),
        (25, J, true),
        (35, F, false),
        (45, J, false),
        (55, D, false),
    ];
    let mut plain = Rig::corne();
    home_row_mods(&mut plain);
    let expected = play(&mut plain, &script);
    assert_eq!(
        expected[..3],
        [
            kb(NONE, &[KeyCode::D]),
            kb(NONE, &[KeyCode::D, KeyCode::F]),
            kb(NONE, &[KeyCode::D, KeyCode::F, KeyCode::J]),
        ]
    );
    let mut rig = Rig::corne();
    home_row_mods(&mut rig);
    rig.set_combo(0, &[J, K], Action::key(KeyCode::ESC));
    assert_eq!(play(&mut rig, &script), expected);
}

#[test]
fn plain_key_release_passes_a_pending_combo_key_at_once() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], COMBO_ACTION);
    let _ = rig.press(K, 0);
    assert!(rig.press(Q, 300).is_empty());

    // `K` up changes nothing about `Q`: it goes out at once and `Q` keeps
    // waiting for `W`.
    let out = rig.release(K, 310);
    assert_eq!(out.reports.as_slice(), [HidReport::EMPTY]);
    assert_eq!(rig.deadline(), Some(350));
    let out = rig.press(W, 320);
    assert_eq!(out.reports.as_slice(), [CAPS]);
}

/// Combo slot 1 is `A+B -> Y` and pending with `A+B+D` still possible.
fn pending_combo_rig() -> Rig {
    let mut rig = Rig::corne();
    rig.set_combo(1, &[A, 29], Action::key(KeyCode::Y));
    rig.set_combo(2, &[A, 29, D], Action::key(KeyCode::Z));
    for id in [1, 2] {
        rig.config.combos[id].timeout_ms = 200;
    }
    assert!(rig.press(A, 5).is_empty());
    assert!(rig.press(29, 10).is_empty());
    assert_eq!(rig.deadline(), Some(205));
    rig
}

#[test]
fn combo_slot_replaced_while_pending_finishes_with_the_matched_binding() {
    for replacement in [[Q, W], [A, 29]] {
        let mut rig = pending_combo_rig();
        rig.set_combo(1, &replacement, Action::key(KeyCode::ESC));
        rig.config.combos[1].timeout_ms = 200;

        let mut reports = rig.tick(205).reports.to_vec();
        reports.extend(rig.release(A, 260).reports);
        reports.extend(rig.release(29, 270).reports);
        assert_eq!(
            reports,
            [kb(NONE, &[KeyCode::Y]), HidReport::EMPTY],
            "replaced by {replacement:?}"
        );
        assert!(rig.engine.is_idle());
    }
}

#[test]
fn combo_slot_replaced_while_its_press_waits_behind_a_hold_tap() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], COMBO_ACTION);
    let _ = rig.press(F, 0);
    let _ = rig.press(Q, 10);
    assert!(rig.press(W, 20).is_empty(), "fired, waiting behind F");
    rig.set_combo(0, &[Q, W], Action::key(KeyCode::ESC));

    let reports = play(
        &mut rig,
        &[(60, F, false), (100, Q, false), (110, W, false)],
    );
    assert_eq!(
        key_downs(&reports),
        [down(NONE, KeyCode::F), down(NONE, KeyCode::CAPS_LOCK)]
    );
}

#[test]
fn combo_modifier_release_does_not_overtake_a_buffered_key() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], Action::key(KeyCode::ESC));
    rig.set_combo(1, &[A, 29], Action::key(KeyCode::LSHIFT));
    let reports = play(
        &mut rig,
        &[
            (0, A, true),
            (10, 29, true),
            (300, Q, true),
            (320, A, false),
            (330, 29, false),
            (380, Q, false),
        ],
    );
    assert_eq!(key_downs(&reports), [down(SHIFT, KeyCode::Q)]);
}

#[test]
fn combo_layer_release_does_not_overtake_a_buffered_key() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], Action::key(KeyCode::ESC));
    rig.set_combo(1, &[A, 29], Action::MomentaryLayer(2));
    let _ = rig.press(A, 0);
    let _ = rig.press(29, 10);
    assert!(rig.press(Q, 300).is_empty());
    let out = rig.release(A, 320);
    assert_eq!(out.reports.as_slice(), [kb(NONE, &[KeyCode::N1])]);
    assert_eq!(out.active_layer_mask, 0b001);
}

#[test]
fn combo_trigger_release_after_the_combo_released_passes_at_once() {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], Action::key(KeyCode::ESC));
    rig.set_combo(1, &[A, 29], Action::key(KeyCode::LSHIFT));
    let _ = rig.press(A, 0);
    let _ = rig.press(29, 10);
    let _ = rig.release(A, 100);
    assert!(rig.press(Q, 300).is_empty());
    // The combo is already up; its last trigger changes nothing.
    assert!(rig.release(29, 310).is_empty());
    assert_eq!(rig.deadline(), Some(350));
}

/// `D` and `F` hold Ctrl and Shift (left home-row profile); returns the key
/// downs of `D F x y x' y' F' D'` with `x`, `y` a combo of `keys`.
fn home_row_mods_and_combo(keys: [u8; 2], combo: Option<KeyCode>) -> Vec<(u8, u8)> {
    let mut rig = Rig::corne();
    rig.set_key(0, D, Action::hold_tap(0, KeyCode::LCTRL, KeyCode::D));
    rig.set_key(0, F, Action::hold_tap(0, KeyCode::LSHIFT, KeyCode::F));
    if let Some(code) = combo {
        rig.set_combo(0, &keys, Action::key(code));
    }
    let [x, y] = keys;
    key_downs(&play(
        &mut rig,
        &[
            (0, D, true),
            (15, F, true),
            (25, x, true),
            (30, y, true),
            (35, x, false),
            (40, y, false),
            (45, F, false),
            (55, D, false),
        ],
    ))
}

#[test]
fn combo_on_the_other_hand_triggers_home_row_mods() {
    let ctrl_shift = Modifiers::LCTRL | Modifiers::LSHIFT;
    assert_eq!(
        home_row_mods_and_combo([I, O], Some(KeyCode::I)),
        [down(ctrl_shift, KeyCode::I)]
    );
    // A combo spanning both hands counts as the other hand.
    assert_eq!(
        home_row_mods_and_combo([R, U], Some(KeyCode::ESC)),
        [down(ctrl_shift, KeyCode::ESC)]
    );
}

#[test]
fn combo_on_the_same_hand_taps_home_row_mods() {
    assert_eq!(
        home_row_mods_and_combo([E, R], Some(KeyCode::ESC)),
        [
            down(NONE, KeyCode::D),
            down(NONE, KeyCode::F),
            down(NONE, KeyCode::ESC)
        ]
    );
}

/// `J` held while num is released behind it, then `Q W` typed: the combo
/// `Q+W -> Esc` is enabled on the layers in `combo_layers`.
fn combo_after_queued_layer_release(combo_layers: u8) -> Vec<(u8, u8)> {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], Action::key(KeyCode::ESC));
    rig.config.combos[0].layer_mask = combo_layers;
    key_downs(&play(
        &mut rig,
        &[
            (0, MO_NUM, true),
            (10, J, true),
            (20, MO_NUM, false),
            (25, Q, true),
            (30, W, true),
            (35, Q, false),
            (40, W, false),
            (45, J, false),
        ],
    ))
}

#[test]
fn combo_layer_is_the_one_physically_held_not_a_queued_release() {
    // Num is physically up when `Q W` are pressed: the base-layer combo
    // fires and the num-only one does not.
    assert_eq!(
        combo_after_queued_layer_release(0b100),
        [down(GUI, KeyCode::Q), down(GUI, KeyCode::W)]
    );
    assert_eq!(
        combo_after_queued_layer_release(0b001),
        [down(GUI, KeyCode::ESC)]
    );
}

#[test]
fn combo_layer_still_held_behind_a_hold_tap_counts() {
    // Num is still down when `Q W` are pressed.
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], Action::key(KeyCode::ESC));
    rig.config.combos[0].layer_mask = 0b100;
    let reports = play(
        &mut rig,
        &[
            (0, MO_NUM, true),
            (10, J, true),
            (25, Q, true),
            (30, W, true),
            (35, Q, false),
            (40, W, false),
            (45, MO_NUM, false),
            (50, J, false),
        ],
    );
    assert_eq!(key_downs(&reports), [down(GUI, KeyCode::ESC)]);
}

/// As [`combo_after_queued_layer_release`], with the num layer held by the
/// combo `A+29` instead of a key.
fn combo_after_queued_combo_layer_release(combo_layers: u8) -> Vec<(u8, u8)> {
    let mut rig = Rig::corne();
    rig.set_combo(0, &[Q, W], Action::key(KeyCode::ESC));
    rig.config.combos[0].layer_mask = combo_layers;
    rig.set_combo(1, &[A, 29], Action::MomentaryLayer(2));
    key_downs(&play(
        &mut rig,
        &[
            (0, A, true),
            (10, 29, true),
            (100, J, true),
            (110, A, false),
            (115, 29, false),
            (120, Q, true),
            (125, W, true),
            (130, Q, false),
            (135, W, false),
            (140, J, false),
        ],
    ))
}

#[test]
fn combo_layer_ignores_a_queued_release_of_a_combo_layer() {
    assert_eq!(
        combo_after_queued_combo_layer_release(0b100),
        [down(GUI, KeyCode::Q), down(GUI, KeyCode::W)]
    );
    assert_eq!(
        combo_after_queued_combo_layer_release(0b001),
        [down(GUI, KeyCode::ESC)]
    );
}

/// `D` is a Ctrl/D home-row mod whose bilateral rule looks at the first key
/// pressed (280 ms tapping term); `Q+W -> Esc` exists if `with_combo`.
fn on_press_home_row_rig(with_combo: bool) -> Rig {
    let mut rig = Rig::corne();
    let mut profile = rig.config.hold_tap_profiles[0];
    profile.hold_trigger_on_release = false;
    rig.config.set_hold_tap_profile(profile).unwrap();
    rig.set_key(0, D, Action::hold_tap(0, KeyCode::LCTRL, KeyCode::D));
    if with_combo {
        rig.set_combo(0, &[Q, W], Action::key(KeyCode::ESC));
    }
    rig
}

#[test]
fn unused_combo_does_not_let_the_tapping_term_overtake_a_press() {
    let script = [
        (0, D, true),
        (270, Q, true),
        (290, Q, false),
        (300, D, false),
    ];
    for with_combo in [false, true] {
        let mut rig = on_press_home_row_rig(with_combo);
        assert_eq!(
            key_downs(&play(&mut rig, &script)),
            [down(NONE, KeyCode::D), down(NONE, KeyCode::Q)],
            "with combo: {with_combo}"
        );
    }
}

#[test]
fn tapping_term_waits_for_a_pending_combo_key_until_the_combo_timeout() {
    let mut rig = on_press_home_row_rig(true);
    let _ = rig.press(D, 0);
    assert_eq!(rig.deadline(), Some(280));
    assert!(rig.press(Q, 270).is_empty());
    // The tapping term waits for `Q`, which waits for its combo.
    assert_eq!(rig.deadline(), Some(320));
    assert!(rig.tick(280).is_empty());
    assert_eq!(rig.deadline(), Some(320));

    // The combo times out: `Q` goes to `D` first, then the tapping term
    // ends; `Q` is on the same hand, so `D` is a tap.
    let out = rig.tick(320);
    assert_eq!(
        out.reports.as_slice(),
        [kb(NONE, &[KeyCode::D]), kb(NONE, &[KeyCode::D, KeyCode::Q])]
    );
    assert_eq!(rig.deadline(), None);
    let _ = rig.release(Q, 330);
    let _ = rig.release(D, 340);
    assert!(rig.engine.is_idle());
}

#[test]
fn combo_completed_after_the_tapping_term_counts_from_its_first_key() {
    let mut rig = on_press_home_row_rig(true);
    let reports = play(
        &mut rig,
        &[
            (0, D, true),
            (270, Q, true),
            (290, W, true),
            (300, Q, false),
            (305, W, false),
            (310, D, false),
        ],
    );
    assert_eq!(
        key_downs(&reports),
        [down(NONE, KeyCode::D), down(NONE, KeyCode::ESC)]
    );
}

#[test]
fn combo_key_pressed_at_the_tapping_term_comes_after_it() {
    let script = [
        (0, D, true),
        (280, Q, true),
        (290, Q, false),
        (300, D, false),
    ];
    for with_combo in [false, true] {
        let mut rig = on_press_home_row_rig(with_combo);
        assert_eq!(
            key_downs(&play(&mut rig, &script)),
            [down(CTRL, KeyCode::Q)],
            "with combo: {with_combo}"
        );
    }
}

#[test]
fn plain_release_past_a_waiting_tapping_term_does_not_decide_it() {
    // `K` was down before `D`; its release after the tapping term must not
    // end the term before `Q`, pressed earlier, is seen.
    let script = [
        (0, K, true),
        (200, D, true),
        (470, Q, true),
        (490, K, false),
        (500, Q, false),
        (510, D, false),
    ];
    let expected = [
        down(NONE, KeyCode::K),
        down(NONE, KeyCode::D),
        down(NONE, KeyCode::Q),
    ];
    for with_combo in [false, true] {
        let mut rig = on_press_home_row_rig(with_combo);
        assert_eq!(
            key_downs(&play(&mut rig, &script)),
            expected,
            "with combo: {with_combo}"
        );
    }
}
