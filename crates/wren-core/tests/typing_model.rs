use wren_core::{
    DynamicConfig, HidReport, KeymapEngine,
    protocol::{Action, ComboDef, ComboKeys, KeyCode as K, Modifiers as M},
};

// Six positions keep this model independent of rollover. Zero toggles the
// live combo binding; all other events are signed Corne positions.
const POS: [i8; 6] = [1, 3, 8, 9, 15, 38];
const BASE: [K; 6] = [K::Q, K::E, K::I, K::O, K::D, K::TAB];
const NUM: [K; 6] = [K::N1, K::N3, K::N8, K::N9, K::D, K::TAB];
type Event = (u64, i8);

fn trace(mut seed: u64, edits: bool) -> Vec<Event> {
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut events = Vec::new();
    let mut held = [false; 6];
    let mut t = 0;
    for _ in 0..32 {
        t += [1, 5, 10, 20, 49, 51, 250][(random() % 7) as usize];
        let i = (random() % 6) as usize;
        if edits && random().is_multiple_of(5) {
            events.push((t, 0));
        } else {
            held[i] = !held[i];
            events.push((t, if held[i] { POS[i] } else { -POS[i] }));
        }
    }
    for (p, down) in POS.into_iter().zip(held) {
        if down {
            t += 1;
            events.push((t, -p));
        }
    }
    events
}

fn layout(dual: bool) -> DynamicConfig {
    let mut c = DynamicConfig::corne_default();
    for (layer, keys) in [(0, BASE), (2, NUM)] {
        for (p, k) in POS.into_iter().zip(keys) {
            let action = match (p, dual) {
                (15, true) => Action::hold_tap(0, K::LCTRL, K::D),
                (38, true) => Action::layer_tap(2, 2, K::TAB),
                (15, false) => Action::key(K::LCTRL),
                (38, false) => Action::MomentaryLayer(2),
                _ => Action::key(k),
            };
            c.set_key(layer, p as u8, action).unwrap();
        }
    }
    c
}

fn bind(c: &mut DynamicConfig, keys: [u8; 2], k: K) {
    c.set_combo(ComboDef {
        id: 0,
        enabled: true,
        layer_mask: ComboDef::ALL_LAYERS,
        timeout_ms: 50,
        keys: ComboKeys::from_slice(&keys).unwrap(),
        action: Action::key(k),
    })
    .unwrap();
}

fn run(mut c: DynamicConfig, seed: u64, events: &[Event]) -> Vec<(u8, u8)> {
    let mut e = KeymapEngine::new();
    let mut prev = HidReport::EMPTY;
    let mut downs = Vec::new();
    let mut possible = [false; 256];
    let mut live = true;
    let mut held = [false; 6];
    let end = (events.last().unwrap().0 + 1000, 0);
    for &(t, p) in events.iter().chain([&end]) {
        let mut check = |r: HidReport, possible: &[bool; 256]| {
            assert_ne!(r, prev, "seed={seed} t={t} {events:?}");
            assert_eq!(r.consumer_usage, 0, "seed={seed} t={t} {events:?}");
            for k in r.keys {
                if k != 0 && !prev.keys.contains(&k) {
                    assert!(
                        possible[k as usize],
                        "unexpected usage {k} seed={seed} t={t} {events:?}"
                    );
                    downs.push((k, r.modifiers));
                }
            }
            prev = r;
        };
        while let Some(d) = e.next_deadline_ms().filter(|&d| d <= t) {
            for r in e.tick(d, &c).reports {
                check(r, &possible);
            }
            assert!(
                e.next_deadline_ms().is_none_or(|n| n > d),
                "deadline stalled seed={seed} t={t} {events:?}"
            );
        }
        if t == end.0 {
            break;
        }
        if p == 0 {
            live = !live;
            if live {
                bind(&mut c, [8, 9], K::X);
            } else {
                bind(&mut c, [2, 4], K::ESC);
            }
            continue;
        }
        let i = POS.iter().position(|&q| q == p.abs()).unwrap();
        held[i] = p > 0;
        if p > 0 {
            // Pending decisions can outlive physical releases; accept either
            // layer's binding for each position seen since the last idle.
            possible[BASE[i].0 as usize] = true;
            possible[NUM[i].0 as usize] = true;
            if live && held[2] && held[3] {
                possible[K::X.0 as usize] = true;
            }
        }
        for r in e.handle_key_event(p.unsigned_abs(), p > 0, t, &c).reports {
            check(r, &possible);
        }
        if e.is_idle() {
            possible.fill(false);
        }
    }
    assert!(
        e.is_idle()
            && e.active_layer_mask() == 1
            && prev == HidReport::EMPTY
            && e.current_report() == prev,
        "seed={seed} {events:?} last={prev:?}"
    );
    downs
}

#[test]
fn random_live_edits_only_emit_possible_usages_and_settle() {
    let mut c = layout(true);
    bind(&mut c, [8, 9], K::X);
    for seed in 1..=256 {
        run(c.clone(), seed, &trace(seed, true));
    }
}

#[test]
fn unused_combo_preserves_order_and_modifiers() {
    let c = layout(true);
    let mut extra = c.clone();
    bind(&mut extra, [1, 2], K::ESC); // W never pressed
    for seed in 1..=256 {
        let events = trace(seed, false);
        let expected = run(c.clone(), seed, &events);
        assert_eq!(
            run(extra.clone(), seed, &events),
            expected,
            "seed={seed} {events:?}"
        );
    }
}

#[test]
fn plain_keys_match_physical_press_model() {
    let c = layout(false);
    for seed in 1..=256 {
        let events = trace(seed, false);
        let mut e = KeymapEngine::new();
        let mut keys = Vec::new();
        let mut num = false;
        let mut mods = 0;
        let mut prev = HidReport::EMPTY;
        for &(t, p) in &events {
            let i = POS.iter().position(|&q| q == p.abs()).unwrap();
            match p.abs() {
                15 => mods = if p > 0 { M::LCTRL.0 } else { 0 },
                38 => num = p > 0,
                _ if p > 0 => keys.push((i, if num { NUM[i] } else { BASE[i] })),
                _ => keys.retain(|&(j, _)| j != i),
            }
            let mut expected = HidReport::EMPTY;
            expected.modifiers = mods;
            for (slot, (_, code)) in expected.keys.iter_mut().zip(&keys) {
                *slot = code.0 as u8;
            }
            let out = e.handle_key_event(p.unsigned_abs(), p > 0, t, &c);
            let changes = (prev != expected).then_some(expected);
            assert!(
                out.reports.iter().eq(changes.iter()),
                "seed={seed} t={t} {events:?} got={:?} expected={changes:?}",
                out.reports
            );
            assert_eq!(e.current_report(), expected, "seed={seed} t={t} {events:?}");
            prev = expected;
        }
        assert!(
            e.is_idle() && e.active_layer_mask() == 1,
            "seed={seed} {events:?}"
        );
    }
}
