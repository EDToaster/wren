//! Random configs and key sequences run through the engine and through the
//! [`reference`](super::reference) copy of it from before held positions
//! became bit sets; everything either one reports must match.

use wren_protocol::{
    Action, ComboDef, Component, HoldTapFlavor, HoldTapProfile, KeyCode, MAX_COMBO_KEYS,
    MAX_COMBOS, MAX_HOLD_TAP_PROFILES, MAX_KEYS, MAX_LAYERS, Modifiers,
};

use super::reference;
use crate::config::DynamicConfig;
use crate::keymap::KeymapEngine;

/// xorshift64*: deterministic and dependency-free.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len() as u64) as usize]
    }
}

/// Usages that collide often: letters, modifiers, a usage the overflow
/// bitmap cannot carry, consumer keys and `NONE`.
fn code(rng: &mut Rng) -> KeyCode {
    match rng.below(10) {
        0 => KeyCode::keyboard(0xE0 + rng.below(8) as u8),
        1 => KeyCode::consumer(rng.pick(&[0xE9, 0xEA, 0xCD])),
        2 => KeyCode::keyboard(rng.pick(&[0x68, 0x70, 0x87])),
        3 => KeyCode::NONE,
        _ => KeyCode::keyboard(0x04 + rng.below(12) as u8),
    }
}

fn mods(rng: &mut Rng) -> Modifiers {
    if rng.chance(60) {
        Modifiers::NONE
    } else {
        Modifiers::from_bits(rng.pick(&[0x01, 0x02, 0x08, 0x03, 0x22]))
    }
}

fn action(rng: &mut Rng) -> Action {
    match rng.below(100) {
        0..=34 => Action::Key {
            code: code(rng),
            mods: mods(rng),
        },
        35..=44 => Action::Transparent,
        45..=49 => Action::NoOp,
        50..=59 => Action::MomentaryLayer(rng.below(MAX_LAYERS as u64 + 1) as u8),
        60..=63 => Action::ToggleLayer(rng.below(MAX_LAYERS as u64 + 1) as u8),
        64..=79 => Action::HoldTap {
            profile_id: rng.below(MAX_HOLD_TAP_PROFILES as u64 + 1) as u8,
            hold_code: code(rng),
            hold_mods: mods(rng),
            tap_code: code(rng),
            tap_mods: mods(rng),
        },
        80..=91 => Action::LayerTap {
            profile_id: rng.below(MAX_HOLD_TAP_PROFILES as u64 + 1) as u8,
            layer: rng.below(MAX_LAYERS as u64 + 1) as u8,
            tap_code: code(rng),
            tap_mods: mods(rng),
        },
        92 => Action::BtSelect(rng.below(4) as u8),
        93 => Action::BtDisconnect(rng.below(4) as u8),
        94 => Action::BtClear,
        95 => Action::OutputToggle,
        96 => Action::Bootloader,
        97 => Action::BootloaderOn(rng.pick(&[Component::Dongle, Component::Left])),
        _ => Action::SleepNow,
    }
}

fn profile(rng: &mut Rng, id: u8, keys: &[u8]) -> HoldTapProfile {
    let window = |rng: &mut Rng| {
        if rng.chance(50) {
            0
        } else {
            rng.below(250) as u16
        }
    };
    HoldTapProfile {
        id,
        flavor: rng.pick(&[
            HoldTapFlavor::HoldPreferred,
            HoldTapFlavor::Balanced,
            HoldTapFlavor::TapPreferred,
        ]),
        tapping_term_ms: rng.pick(&[0, 1, 50, 150, 200, 280]),
        quick_tap_ms: window(rng),
        require_prior_idle_ms: window(rng),
        hold_trigger_on_release: rng.chance(40),
        hold_trigger_mask: if rng.chance(50) {
            0
        } else {
            keys.iter()
                .filter(|_| rng.chance(50))
                .fold(0, |mask, key| mask | 1 << key)
        },
    }
}

fn combo(rng: &mut Rng, id: u8, keys: &[u8]) -> ComboDef {
    let mut combo_keys = wren_protocol::ComboKeys::new();
    for _ in 0..rng.below(MAX_COMBO_KEYS as u64 + 1) {
        let key = rng.pick(keys);
        if !combo_keys.contains(&key) {
            let _ = combo_keys.push(key);
        }
    }
    ComboDef {
        id,
        enabled: rng.chance(85),
        layer_mask: if rng.chance(50) {
            ComboDef::ALL_LAYERS
        } else {
            rng.next() as u8
        },
        timeout_ms: rng.pick(&[0, 1, 20, 50, 80, 200]),
        keys: combo_keys,
        action: action(rng),
    }
}

/// A config whose `keys` do anything at all, with layers, hold-taps and
/// combos among them.
fn random_config(rng: &mut Rng, keys: &[u8]) -> DynamicConfig {
    let mut config = DynamicConfig::default();
    for layer in &mut config.layers {
        for key in keys {
            layer[usize::from(*key)] = action(rng);
        }
    }
    for (id, profile_slot) in config.hold_tap_profiles.iter_mut().enumerate() {
        if rng.chance(70) {
            *profile_slot = profile(rng, id as u8, keys);
        }
    }
    for (id, combo_slot) in config.combos.iter_mut().enumerate() {
        if rng.chance(60) {
            *combo_slot = combo(rng, id as u8, keys);
        }
    }
    config
}

/// Edits the config the way the configurator can while keys are down.
fn edit_config(rng: &mut Rng, config: &mut DynamicConfig, keys: &[u8]) {
    match rng.below(3) {
        0 => {
            let layer = rng.below(MAX_LAYERS as u64) as usize;
            config.layers[layer][usize::from(rng.pick(keys))] = action(rng);
        }
        1 => {
            let id = rng.below(MAX_HOLD_TAP_PROFILES as u64) as u8;
            config.hold_tap_profiles[usize::from(id)] = profile(rng, id, keys);
        }
        _ => {
            let id = rng.below(MAX_COMBOS as u64) as u8;
            config.combos[usize::from(id)] = combo(rng, id, keys);
        }
    }
}

fn assert_same(new: &KeymapEngine, old: &reference::KeymapEngine, step: usize) {
    assert_eq!(new.current_report(), old.current_report(), "step {step}");
    assert_eq!(
        new.next_deadline_ms(),
        old.next_deadline_ms(),
        "step {step}"
    );
    assert_eq!(
        new.active_layer_mask(),
        old.active_layer_mask(),
        "step {step}"
    );
    assert_eq!(new.locked_layer(), old.locked_layer(), "step {step}");
    assert_eq!(
        new.highest_active_layer(),
        old.highest_active_layer(),
        "step {step}"
    );
    assert_eq!(new.pressed_keys(), old.pressed_keys(), "step {step}");
    assert_eq!(new.is_idle(), old.is_idle(), "step {step}");
}

fn differential(seed: u64, steps: usize) {
    let mut rng = Rng(seed);
    let base = DynamicConfig::corne_default();
    // A handful of keys, so that they meet in combos and hold-taps often.
    let mut keys = std::vec::Vec::new();
    while keys.len() < 3 + rng.below(8) as usize {
        let key = rng.below(u64::from(base.key_count)) as u8;
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    let mut config = if rng.chance(15) {
        base
    } else {
        random_config(&mut rng, &keys)
    };
    let mut new = KeymapEngine::new();
    let mut old = reference::KeymapEngine::new();
    let mut now: u64 = rng.below(1_000);

    for step in 0..steps {
        now = match rng.below(100) {
            0 => now.saturating_add(rng.below(5_000)),
            1 => now.saturating_sub(rng.below(100)),
            2 => u64::MAX - rng.below(500),
            3..=40 => now,
            _ => now.saturating_add(rng.below(120)),
        };
        match rng.below(1_000) {
            0..=399 => {
                let key = if rng.chance(97) {
                    rng.pick(&keys)
                } else {
                    rng.pick(&[config.key_count, MAX_KEYS as u8, 70, u8::MAX])
                };
                let pressed = new.pressed_keys() >> key.min(63) & 1 == 0 || rng.chance(10);
                assert_eq!(
                    new.handle_key_event(key, pressed, now, &config),
                    old.handle_key_event(key, pressed, now, &config),
                    "step {step}: key {key} pressed {pressed}"
                );
            }
            400..=799 => {
                let held = new.pressed_keys();
                let key = match keys.iter().copied().filter(|k| held >> k & 1 == 1).count() {
                    0 => rng.pick(&keys),
                    n => {
                        let nth = rng.below(n as u64) as usize;
                        keys.iter()
                            .copied()
                            .filter(|k| held >> k & 1 == 1)
                            .nth(nth)
                            .unwrap()
                    }
                };
                assert_eq!(
                    new.handle_key_event(key, false, now, &config),
                    old.handle_key_event(key, false, now, &config),
                    "step {step}: release {key}"
                );
            }
            800..=899 => {
                let at = new
                    .next_deadline_ms()
                    .filter(|_| rng.chance(70))
                    .unwrap_or(now);
                now = now.max(at);
                assert_eq!(
                    new.tick(now, &config),
                    old.tick(now, &config),
                    "step {step}: tick"
                );
            }
            900..=914 => assert_eq!(new.leave_host(), old.leave_host(), "step {step}"),
            915..=929 => assert_eq!(new.step_away(), old.step_away(), "step {step}"),
            930..=944 => {
                new.step_back();
                old.step_back();
            }
            945..=949 => {
                new.forget_away();
                old.forget_away();
            }
            950..=964 => {
                let key = if rng.chance(90) {
                    rng.pick(&keys)
                } else {
                    rng.pick(&[MAX_KEYS as u8, 100, u8::MAX])
                };
                assert_eq!(
                    new.drop_key(key, now, &config),
                    old.drop_key(key, now, &config),
                    "step {step}: drop {key}"
                );
            }
            965..=974 => {
                let mask = keys
                    .iter()
                    .filter(|_| rng.chance(30))
                    .fold(0, |mask, key| mask | 1 << key);
                new.keys_up(mask);
                old.keys_up(mask);
            }
            975..=984 => {
                let layer = rng.below(MAX_LAYERS as u64 + 2) as u8;
                new.lock_layer(layer);
                old.lock_layer(layer);
            }
            985..=989 => assert_eq!(new.reset(), old.reset(), "step {step}: reset"),
            _ => edit_config(&mut rng, &mut config, &keys),
        }
        assert_same(&new, &old, step);
    }
}

#[test]
fn bit_set_engine_matches_the_original() {
    for seed in 1..=400u64 {
        differential(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15), 2_000);
    }
}
