use wren_core::{
    DynamicConfig, HidReport, KeymapEngine,
    protocol::{Action, ComboDef, ComboKeys, KeyCode as K, Modifiers as M},
};

fn combo(id: u8, keys: &[u8], action: Action, timeout_ms: u16) -> ComboDef {
    ComboDef {
        id,
        enabled: true,
        layer_mask: ComboDef::ALL_LAYERS,
        timeout_ms,
        keys: ComboKeys::from_slice(keys).unwrap(),
        action,
    }
}

fn with_qw(mut c: DynamicConfig) -> DynamicConfig {
    c.set_combo(combo(0, &[1, 2], Action::key(K::ESC), 50))
        .unwrap();
    c
}

// Signed Corne positions: negative releases; zero just advances the clock.
fn replay(c: &DynamicConfig, events: &[(u64, i8)]) -> Vec<(K, M)> {
    let mut engine = KeymapEngine::new();
    let mut reports = Vec::new();
    for &(t, p) in events {
        while let Some(d) = engine.next_deadline_ms().filter(|&d| d <= t) {
            reports.extend(engine.tick(d, c).reports);
        }
        if p != 0 {
            reports.extend(
                engine
                    .handle_key_event(p.unsigned_abs(), p > 0, t, c)
                    .reports,
            );
        }
    }
    assert!(engine.is_idle());
    assert_eq!(engine.active_layer_mask(), 1);
    assert_eq!(engine.current_report(), HidReport::EMPTY);
    downs(&reports)
}

fn downs(reports: &[HidReport]) -> Vec<(K, M)> {
    let mut prev = HidReport::EMPTY;
    let mut result = Vec::new();
    for &r in reports {
        for k in r.keys {
            if k != 0 && !prev.keys.contains(&k) {
                result.push((K::keyboard(k), M(r.modifiers)));
            }
        }
        if r.consumer_usage != 0 && prev.consumer_usage != r.consumer_usage {
            result.push((K::consumer(r.consumer_usage), M(r.modifiers)));
        }
        prev = r;
    }
    assert_eq!(prev, HidReport::EMPTY);
    result
}

#[test]
fn num_release_cannot_overtake_buffered_q() {
    let c = DynamicConfig::corne_default();
    for cfg in [&c, &with_qw(c.clone())] {
        assert_eq!(
            replay(
                cfg,
                &[(0, 37), (10, 19), (20, 1), (35, -37), (45, -1), (50, -19)]
            ),
            [(K::N1, M::LGUI)]
        );
    }
}

#[test]
fn layer_specific_combo_after_queued_num_release_uses_base() {
    let events = &[
        (0, 37),
        (10, 19),
        (20, -37),
        (25, 1),
        (30, 2),
        (35, -1),
        (40, -2),
        (45, -19),
    ];
    let mut c = DynamicConfig::corne_default();
    let mut qw = combo(0, &[1, 2], Action::key(K::ESC), 50);
    qw.layer_mask = 1 << 2;
    c.set_combo(qw.clone()).unwrap();
    assert_eq!(replay(&c, events), [(K::Q, M::LGUI), (K::W, M::LGUI)]);
    qw.layer_mask = 1;
    c.set_combo(qw).unwrap();
    assert_eq!(replay(&c, events), [(K::ESC, M::LGUI)]);
}

#[test]
fn num_released_last() {
    assert_eq!(
        replay(
            &DynamicConfig::corne_default(),
            &[(0, 37), (10, 19), (20, 1), (45, -1), (50, -19), (55, -37)]
        ),
        [(K::N1, M::LGUI)]
    );
}

fn num_tab() -> DynamicConfig {
    let mut c = DynamicConfig::corne_default();
    c.set_key(0, 38, Action::layer_tap(2, 2, K::TAB)).unwrap();
    c
}

const ROLL: &[(u64, i8)] = &[(0, 38), (20, 1), (35, -38), (50, -1)];

#[test]
fn hold_preferred_num_tab() {
    assert_eq!(replay(&num_tab(), ROLL), [(K::N1, M::NONE)]);
}

#[test]
fn unused_combo_preserves_layer_tap() {
    let c = with_qw(num_tab());
    assert_eq!(replay(&c, ROLL), [(K::N1, M::NONE)]);
    assert_eq!(
        replay(&c, &[(0, 38), (20, 1), (35, -1), (50, -38)]),
        [(K::N1, M::NONE)]
    );
}

#[test]
fn pending_combo_cannot_fire_replacement() {
    let mut c = DynamicConfig::corne_default();
    c.set_combo(combo(0, &[13, 27], Action::key(K::X), 10))
        .unwrap();
    c.set_combo(combo(1, &[13, 29], Action::key(K::Y), 200))
        .unwrap();
    c.set_combo(combo(2, &[13, 29, 15], Action::key(K::Z), 200))
        .unwrap();
    let mut e = KeymapEngine::new();
    let mut reports = Vec::new();
    reports.extend(e.handle_key_event(13, true, 5, &c).reports);
    reports.extend(e.handle_key_event(29, true, 10, &c).reports);
    reports.extend(e.tick(60, &c).reports);
    assert!(reports.is_empty());
    c.set_combo(combo(1, &[1, 2], Action::key(K::ESC), 200))
        .unwrap();
    reports.extend(e.tick(205, &c).reports);
    reports.extend(e.handle_key_event(13, false, 260, &c).reports);
    reports.extend(e.handle_key_event(29, false, 270, &c).reports);
    assert!(e.is_idle() && e.current_report().is_empty());
    let got = downs(&reports);
    assert!(
        got == [(K::Y, M::NONE)] || got == [(K::A, M::NONE), (K::B, M::NONE)],
        "{got:?}"
    );
}

#[test]
fn physical_mod_and_layer_cover_buffered_q() {
    let c = with_qw(DynamicConfig::corne_default());
    assert_eq!(
        replay(&c, &[(0, 12), (300, 1), (320, -12), (380, -1)]),
        [(K::Q, M::LSHIFT)]
    );
    assert_eq!(
        replay(&c, &[(0, 37), (300, 1), (320, -37), (380, -1)]),
        [(K::N1, M::NONE)]
    );
}

fn check_combo_hold(action: Action, expected: (K, M)) {
    let mut c = with_qw(DynamicConfig::corne_default());
    c.set_combo(combo(1, &[13, 29], action, 50)).unwrap();
    for (a, b) in [(13, 29), (29, 13)] {
        assert_eq!(
            replay(
                &c,
                &[(0, 13), (10, 29), (300, 1), (320, -a), (330, -b), (380, -1)]
            ),
            [expected]
        );
    }
}

#[test]
fn combo_shift_covers_buffered_q() {
    check_combo_hold(Action::key(K::LSHIFT), (K::Q, M::LSHIFT));
}

#[test]
fn combo_layer_covers_buffered_q() {
    check_combo_hold(Action::MomentaryLayer(2), (K::N1, M::NONE));
}

#[test]
fn equal_and_plus_retrigger_in_either_order() {
    for (first, second) in [(M::NONE, M::LSHIFT), (M::LSHIFT, M::NONE)] {
        let mut c = DynamicConfig::corne_default();
        c.set_key(0, 1, Action::key_with_mods(K::EQUAL, first))
            .unwrap();
        c.set_key(0, 2, Action::key_with_mods(K::EQUAL, second))
            .unwrap();
        for (a, b) in [(1, 2), (2, 1)] {
            assert_eq!(
                replay(&c, &[(0, 1), (10, 2), (20, -a), (30, -b)]),
                [(K::EQUAL, first), (K::EQUAL, second)]
            );
        }
    }
}

#[test]
fn same_chord_stays_down() {
    let mut c = DynamicConfig::corne_default();
    for p in [1, 2] {
        c.set_key(0, p, Action::key_with_mods(K::EQUAL, M::LSHIFT))
            .unwrap();
    }
    assert_eq!(
        replay(&c, &[(0, 1), (10, 2), (20, -1), (30, -2)]),
        [(K::EQUAL, M::LSHIFT)]
    );
}

#[test]
fn full_capture_and_combo_buffers_preserve_every_chord_edge() {
    let mut c = DynamicConfig::corne_default();
    let mut profile = c.hold_tap_profile(2).unwrap();
    profile.flavor = wren_core::protocol::HoldTapFlavor::TapPreferred;
    c.set_hold_tap_profile(profile).unwrap();
    c.set_key(0, 0, Action::hold_tap(2, K::EQUAL, K::TAB))
        .unwrap();
    let chord = |p: u8| if p % 2 == 1 { M::LSHIFT } else { M::NONE };
    for p in 1..=21 {
        c.set_key(0, p, Action::key_with_mods(K::EQUAL, chord(p)))
            .unwrap();
    }
    c.set_key(0, 22, Action::key_with_mods(K::EQUAL, M::LSHIFT))
        .unwrap();
    // Two candidates keep four keys pending. Four active combos mean
    // that even a complete match must fall back to individual presses.
    for id in 0..2 {
        c.set_combo(combo(id, &[17, 18, 19, 20], Action::key(K::ESC), 50))
            .unwrap();
    }
    for id in 2..6 {
        c.set_combo(combo(id, &[22 + 2 * id, 23 + 2 * id], Action::NoOp, 50))
            .unwrap();
    }
    let mut e = KeymapEngine::new();
    let mut reports = Vec::new();
    for p in (26..34).chain([22]).chain(0..=20) {
        reports.extend(e.handle_key_event(p, true, 0, &c).reports);
    }
    // The next press drains a hold-tap, 16 captured keys, four pending
    // keys and itself. Each retrigger needs both an up and a down.
    reports.extend(e.handle_key_event(21, true, 1, &c).reports);
    for p in (0..=22).chain(26..34) {
        reports.extend(e.handle_key_event(p, false, 2, &c).reports);
    }
    let expected: Vec<_> = std::iter::once((K::EQUAL, M::LSHIFT))
        .chain((0..=21).map(|p| (K::EQUAL, chord(p))))
        .collect();
    assert_eq!(downs(&reports), expected);
    assert!(e.is_idle());
}

#[test]
fn parenthesis_then_nine() {
    // Reach num, not the system layer, with nav held.
    let mut c = DynamicConfig::corne_default();
    c.set_key(1, 37, Action::Transparent).unwrap();
    assert_eq!(
        replay(
            &c,
            &[
                (0, 40),
                (10, 31),
                (20, 37),
                (30, 27),
                (40, -31),
                (50, -27),
                (60, -37),
                (70, -40)
            ]
        ),
        [(K::N9, M::LSHIFT), (K::N9, M::NONE)]
    );
}

fn home_row() -> DynamicConfig {
    let mut c = DynamicConfig::corne_default();
    c.set_key(0, 15, Action::hold_tap(0, K::LCTRL, K::D))
        .unwrap();
    c.set_key(0, 16, Action::hold_tap(0, K::LSHIFT, K::F))
        .unwrap();
    c
}

#[test]
fn pending_same_hand_press_precedes_hold_tap_deadline() {
    let mut c = home_row();
    let mut profile = c.hold_tap_profile(0).unwrap();
    profile.hold_trigger_on_release = false;
    c.set_hold_tap_profile(profile).unwrap();
    let events = &[(0, 15), (270, 1), (290, -1), (300, -15)];
    let expected = [(K::D, M::NONE), (K::Q, M::NONE)];
    assert_eq!(replay(&c, events), expected);
    assert_eq!(replay(&with_qw(c), events), expected);
}

#[test]
fn home_row_mods_with_plain_i() {
    assert_eq!(
        replay(
            &home_row(),
            &[(0, 15), (15, 16), (25, 8), (35, -8), (45, -16), (55, -15)]
        ),
        [(K::I, M::LCTRL | M::LSHIFT)]
    );
}

#[test]
fn home_row_mods_with_opposite_or_mixed_combo() {
    for other in [9, 1] {
        let mut c = home_row();
        c.set_combo(combo(0, &[8, other], Action::key(K::I), 50))
            .unwrap();
        assert_eq!(
            replay(
                &c,
                &[
                    (0, 15),
                    (15, 16),
                    (25, 8),
                    (30, other as i8),
                    (35, -8),
                    (40, -(other as i8)),
                    (45, -16),
                    (55, -15)
                ]
            ),
            [(K::I, M::LCTRL | M::LSHIFT)]
        );
    }
}

#[test]
fn consumer_chord_has_modifiers() {
    let mut c = DynamicConfig::corne_default();
    let mods = M::LSHIFT | M::LALT;
    c.set_key(0, 1, Action::key_with_mods(K::C_VOL_UP, mods))
        .unwrap();
    assert_eq!(replay(&c, &[(0, 1), (50, -1)]), [(K::C_VOL_UP, mods)]);
}

#[test]
fn latest_held_chord_includes_consumer_keys() {
    let mut c = DynamicConfig::corne_default();
    c.set_key(0, 1, Action::key_with_mods(K::C_VOL_UP, M::LALT))
        .unwrap();
    c.set_key(0, 2, Action::key_with_mods(K::W, M::LSHIFT))
        .unwrap();
    let mut e = KeymapEngine::new();
    for (t, p, mods) in [
        (0, 2i8, M::LSHIFT),
        (1, 1, M::LALT),
        (2, -1, M::LSHIFT),
        (3, 1, M::LALT),
        (4, -2, M::LALT),
        (5, -1, M::NONE),
    ] {
        let _ = e.handle_key_event(p.unsigned_abs(), p > 0, t, &c);
        assert_eq!(e.current_report().modifiers, mods.0);
    }
    assert!(e.current_report().is_empty());
}

#[test]
fn plain_release_does_not_wait_for_combo_timeout() {
    let c = with_qw(DynamicConfig::corne_default());
    let mut e = KeymapEngine::new();
    let _ = e.handle_key_event(3, true, 0, &c);
    assert!(e.current_report().keys.contains(&(K::E.0 as u8)));
    let _ = e.handle_key_event(1, true, 10, &c);
    let out = e.handle_key_event(3, false, 20, &c);
    assert!(!out.last_report().unwrap().keys.contains(&(K::E.0 as u8)));
}
