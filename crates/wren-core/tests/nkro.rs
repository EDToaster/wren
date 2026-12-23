use wren_core::{
    DynamicConfig, HidReport, KeymapEngine,
    protocol::{Action, KeyCode as K, MAX_KEYS, Modifiers as M},
};

fn layout(count: u8) -> DynamicConfig {
    let mut c = DynamicConfig::corne_default();
    c.key_count = count;
    for p in 0..count {
        c.set_key(0, p, Action::key(K::keyboard(p + 4))).unwrap();
    }
    c
}

fn press(e: &mut KeymapEngine, c: &DynamicConfig, n: u8) -> HidReport {
    for p in 0..n {
        let _ = e.handle_key_event(p, true, p.into(), c);
    }
    e.current_report()
}

#[test]
fn seven_fourteen_and_full_board() {
    for n in [7, 14, 42, MAX_KEYS as u8] {
        let c = layout(42.max(n));
        let mut e = KeymapEngine::new();
        let report = press(&mut e, &c, n);
        assert_eq!(report.keys, [4, 5, 6, 7, 8, 9]);
        for k in 0..=u8::MAX {
            assert_eq!(
                report.overflow_contains(k),
                (10..4 + n).contains(&k),
                "n={n}, k={k}"
            );
        }
        for p in 0..n {
            let _ = e.handle_key_event(p, false, (n + p).into(), &c);
        }
        assert_eq!(e.current_report(), HidReport::EMPTY);
        assert!(e.is_idle());
    }
}

#[test]
fn overflow_never_migrates_to_a_free_slot() {
    let c = layout(42);
    let mut e = KeymapEngine::new();
    let full = press(&mut e, &c, 7);
    assert!(full.overflow_contains(10));
    let _ = e.handle_key_event(2, false, 10, &c);
    assert_eq!(e.current_report().keys, [4, 5, 7, 8, 9, 0]);
    assert_eq!(e.current_report().overflow, full.overflow);
    let _ = e.handle_key_event(7, true, 20, &c);
    assert_eq!(e.current_report().keys, [4, 5, 7, 8, 9, 11]);
    assert_eq!(e.current_report().overflow, full.overflow);
}

#[test]
fn above_bitmap_range_waits_for_a_slot() {
    let mut c = layout(42);
    c.set_key(0, 6, Action::key(K::keyboard(0x68))).unwrap();
    c.set_key(0, 7, Action::key(K::keyboard(0x67))).unwrap();
    let mut e = KeymapEngine::new();
    let full = press(&mut e, &c, 7);
    assert_eq!(full.keys, [4, 5, 6, 7, 8, 9]);
    assert_eq!(full.overflow, HidReport::EMPTY.overflow);
    let _ = e.handle_key_event(7, true, 10, &c);
    assert!(e.current_report().overflow_contains(0x67));
    let _ = e.handle_key_event(0, false, 20, &c);
    assert_eq!(e.current_report().keys, [5, 6, 7, 8, 9, 0x68]);
    assert!(e.current_report().overflow_contains(0x67));
}

#[test]
fn queued_high_usages_wait_in_press_order_without_moving_overflow() {
    let mut c = layout(42);
    // The first two extra keys share a usage, so its first release must
    // neither clear the bitmap nor let that usage claim a free slot.
    for (p, usage) in [(6, 0x67), (7, 0x67), (8, 0x68), (9, 0x69), (10, 0x6a)] {
        c.set_key(0, p, Action::key(K::keyboard(usage))).unwrap();
    }
    let mut e = KeymapEngine::new();
    let full = press(&mut e, &c, 8);
    assert!(full.overflow_contains(0x67));
    for p in [10, 8, 9] {
        assert!(e.handle_key_event(p, true, 10, &c).reports.is_empty());
    }
    for p in [6, 8] {
        assert!(e.handle_key_event(p, false, 11, &c).reports.is_empty());
    }
    for (p, expected) in [(0, [5, 6, 7, 8, 9, 0x6a]), (2, [5, 7, 8, 9, 0x6a, 0x69])] {
        let out = e.handle_key_event(p, false, 12, &c);
        let report = out.last_report().unwrap();
        assert_eq!(report.keys, expected);
        assert_eq!(report.overflow, full.overflow);
    }
    let _ = e.handle_key_event(7, false, 13, &c);
    assert_eq!(e.current_report().overflow, HidReport::EMPTY.overflow);
}

#[test]
fn overflow_usage_retriggers_with_new_chord() {
    let mut c = layout(42);
    c.set_key(0, 6, Action::key(K::EQUAL)).unwrap();
    c.set_key(0, 7, Action::key_with_mods(K::EQUAL, M::LSHIFT))
        .unwrap();
    let mut e = KeymapEngine::new();
    let initial = press(&mut e, &c, 7);
    let usage = K::EQUAL.0 as u8;
    assert!(initial.overflow_contains(usage));
    let mut down = true;
    let mut edges = Vec::new();
    for (t, p, pressed) in [(10, 7, true), (20, 7, false), (30, 6, false)] {
        for r in e.handle_key_event(p, pressed, t, &c).reports {
            assert_eq!(r.keys, initial.keys);
            if down != r.overflow_contains(usage) {
                down = !down;
                edges.push((t, down, if down { r.modifiers } else { 0 }));
            }
        }
    }
    assert_eq!(
        edges,
        [(10, false, 0), (10, true, M::LSHIFT.0), (30, false, 0)]
    );
}

#[test]
fn random_transitions_report_exactly_the_held_set() {
    let c = layout(42);
    for seed in 1..=16u64 {
        let mut rng = seed;
        let mut e = KeymapEngine::new();
        let mut held = [false; 256];
        let mut history = Vec::new();
        for t in 0..256 {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            let p = (rng % 42) as u8;
            let k = (p + 4) as usize;
            held[k] = !held[k];
            history.push((p, held[k]));
            let out = e.handle_key_event(p, held[k], t, &c);
            let r = e.current_report();
            assert_eq!(out.reports.as_slice(), &[r], "seed={seed} {history:?}");
            for u in 0..=u8::MAX {
                assert_eq!(
                    r.contains(u),
                    held[u as usize],
                    "seed={seed} usage={u} {history:?}"
                );
            }
            for key in r.keys {
                assert!(!r.overflow_contains(key), "seed={seed} {history:?}");
            }
        }
    }
}
