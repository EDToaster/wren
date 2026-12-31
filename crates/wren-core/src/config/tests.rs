//! Tests of the factory config, validation and flash encoding.

use std::string::ToString;
use std::vec;
use std::vec::Vec;

use wren_protocol::{
    Action, CodecError, ComboDef, ComboKeys, Component, DonglePower, HoldTapFlavor, HoldTapProfile,
    KeyCode, MAX_COMBOS, MAX_HOLD_TAP_PROFILES, MAX_KEYS, MAX_LAYERS, Modifiers, PROTOCOL_VERSION,
    PowerPolicy, RpcError,
};

use super::{
    ALLOWED_TX_POWER_DBM, ConfigError, DEFAULT_COMBO_TIMEOUT_MS, DynamicConfig, validate_action,
    validate_dongle_power, validate_power_policy,
};

// ---------------------------------------------------------------------
// The factory layout, written in ZMK notation
// ---------------------------------------------------------------------

/// The base layer, as in `edtoaster-zmk-keymaps/config/corne.keymap`.
const ZMK_BASE: &str = "
&kp ESC     &kp Q  &kp W  &kp E     &kp R            &kp T        &kp Y          &kp U            &kp I      &kp O    &kp P     &kp BACKSLASH
&kp LSHIFT  &kp A  &kp S  &kp D     &hml LEFT_GUI F  &kp G        &kp H          &hmr LEFT_GUI J  &kp K      &kp L    &kp SEMI  &kp SINGLE_QUOTE
&kp LCTRL   &kp Z  &kp X  &kp C     &kp V            &kp B        &kp N          &kp M            &kp COMMA  &kp DOT  &kp FSLH  &kp ENTER
                          &kp LALT  &mo 2            &kp SPACE    &kp BACKSPACE  &mo 1            &kp TAB
";

/// The nav layer.
const ZMK_NAV: &str = "
&kp GRAVE  &kp F1  &kp F2  &kp F3  &kp F10  &bt BT_SEL 0    &trans      &kp MINUS   &kp EQUAL   &trans            &trans             &trans
&trans     &kp F4  &kp F5  &kp F6  &kp F11  &bt BT_SEL 1    &trans      &kp LEFT    &kp DOWN    &kp UP            &kp RIGHT          &trans
&trans     &kp F7  &kp F8  &kp F9  &kp F12  &bt BT_SEL 2    &trans      &kp LS(N9)  &kp LS(N0)  &kp LEFT_BRACKET  &kp RIGHT_BRACKET  &kp C_PLAY_PAUSE
                           &trans  &mo 3    &trans          &trans      &trans      &trans
";

/// The num layer.
const ZMK_NUM: &str = "
&kp TAB  &kp N1  &kp N2  &kp N3  &kp N0  &trans    &trans   &trans  &trans  &trans  &trans  &trans
&trans   &kp N4  &kp N5  &kp N6  &trans  &trans    &trans   &trans  &trans  &trans  &trans  &trans
&trans   &kp N7  &kp N8  &kp N9  &trans  &trans    &trans   &trans  &trans  &trans  &trans  &trans
                         &trans  &trans  &trans    &kp DEL  &mo 3   &trans
";

/// The system layer. `&bootloader` takes the board to reboot; ZMK's own
/// takes no argument.
const ZMK_SYSTEM: &str = "
&trans  &trans  &trans  &trans  &trans  &trans    &bt BT_CLR  &trans  &trans  &trans  &trans  &bootloader DONGLE
&trans  &trans  &trans  &trans  &trans  &trans    &trans      &trans  &trans  &trans  &trans  &bootloader LEFT
&trans  &trans  &trans  &trans  &trans  &trans    &trans      &trans  &trans  &trans  &trans  &bootloader RIGHT
                        &trans  &trans  &trans    &trans      &trans  &trans
";

/// Translates a ZMK key name to a [`KeyCode`] using the raw HID usage IDs
/// (USB HID Usage Tables, Keyboard page 0x07 and Consumer page 0x0C), not
/// the `KeyCode` constants, so the constants are checked as well.
fn zmk_key(name: &str) -> KeyCode {
    let usage: u8 = match name {
        "ENTER" => 0x28,
        "ESC" => 0x29,
        "BACKSPACE" => 0x2A,
        "TAB" => 0x2B,
        "SPACE" => 0x2C,
        "MINUS" => 0x2D,
        "EQUAL" => 0x2E,
        "LEFT_BRACKET" => 0x2F,
        "RIGHT_BRACKET" => 0x30,
        "BACKSLASH" => 0x31,
        "SEMI" => 0x33,
        "SINGLE_QUOTE" => 0x34,
        "GRAVE" => 0x35,
        "COMMA" => 0x36,
        "DOT" => 0x37,
        "FSLH" => 0x38,
        "DEL" => 0x4C,
        "RIGHT" => 0x4F,
        "LEFT" => 0x50,
        "DOWN" => 0x51,
        "UP" => 0x52,
        "LCTRL" => 0xE0,
        "LSHIFT" => 0xE1,
        "LALT" => 0xE2,
        "LEFT_GUI" => 0xE3,
        "N0" => 0x27,
        "C_PLAY_PAUSE" => return KeyCode(0x8000 | 0x00CD),
        _ => {
            let bytes = name.as_bytes();
            match bytes {
                [letter @ b'A'..=b'Z'] => 0x04 + (letter - b'A'),
                [b'N', digit @ b'1'..=b'9'] => 0x1E + (digit - b'1'),
                [b'F', digits @ ..] => {
                    let n: u8 = std::str::from_utf8(digits).unwrap().parse().unwrap();
                    assert!((1..=12).contains(&n), "unknown key {name}");
                    0x3A + (n - 1)
                }
                _ => panic!("unknown key {name}"),
            }
        }
    };
    KeyCode(u16::from(usage))
}

/// Parses a ZMK `bindings` block into actions.
fn parse_zmk_bindings(bindings: &str) -> Vec<Action> {
    let mut tokens = bindings.split_whitespace();
    let mut actions = Vec::new();
    while let Some(behavior) = tokens.next() {
        let mut arg = || tokens.next().expect("behavior argument");
        let action = match behavior {
            "&kp" => {
                let key = arg();
                match key.strip_prefix("LS(").and_then(|k| k.strip_suffix(')')) {
                    Some(shifted) => Action::Key {
                        code: zmk_key(shifted),
                        mods: Modifiers(0x02),
                    },
                    None => Action::Key {
                        code: zmk_key(key),
                        mods: Modifiers(0),
                    },
                }
            }
            "&hml" | "&hmr" => Action::HoldTap {
                profile_id: u8::from(behavior == "&hmr"),
                hold_code: zmk_key(arg()),
                hold_mods: Modifiers(0),
                tap_code: zmk_key(arg()),
                tap_mods: Modifiers(0),
            },
            "&mo" => Action::MomentaryLayer(arg().parse().unwrap()),
            "&bt" => match arg() {
                "BT_SEL" => Action::BtSelect(arg().parse().unwrap()),
                "BT_CLR" => Action::BtClear,
                other => panic!("unknown bt command {other}"),
            },
            "&bootloader" => Action::BootloaderOn(match arg() {
                "DONGLE" => Component::Dongle,
                "LEFT" => Component::Left,
                "RIGHT" => Component::Right,
                other => panic!("unknown board {other}"),
            }),
            "&trans" => Action::Transparent,
            other => panic!("unknown behavior {other}"),
        };
        actions.push(action);
    }
    actions
}

#[test]
fn factory_layers_match_key_for_key() {
    let config = DynamicConfig::corne_default();
    for (layer, bindings) in [ZMK_BASE, ZMK_NAV, ZMK_NUM, ZMK_SYSTEM]
        .into_iter()
        .enumerate()
    {
        let expected = parse_zmk_bindings(bindings);
        assert_eq!(expected.len(), 42, "layer {layer}");
        for (key, expected) in expected.iter().enumerate() {
            assert_eq!(
                config.layers[layer][key], *expected,
                "layer {layer}, key {key}"
            );
            assert_eq!(config.action_at(layer as u8, key as u8), *expected);
        }
    }
}

#[test]
fn factory_home_row_mods_are_exact() {
    let config = DynamicConfig::corne_default();

    assert_eq!(
        config.layers[0][16],
        Action::HoldTap {
            profile_id: 0,
            hold_code: KeyCode::LGUI,
            hold_mods: Modifiers::NONE,
            tap_code: KeyCode::F,
            tap_mods: Modifiers::NONE,
        }
    );
    assert_eq!(
        config.layers[0][19],
        Action::HoldTap {
            profile_id: 1,
            hold_code: KeyCode::LGUI,
            hold_mods: Modifiers::NONE,
            tap_code: KeyCode::J,
            tap_mods: Modifiers::NONE,
        }
    );

    let hml = HoldTapProfile {
        id: 0,
        flavor: HoldTapFlavor::Balanced,
        tapping_term_ms: 280,
        quick_tap_ms: 175,
        require_prior_idle_ms: 150,
        hold_trigger_on_release: true,
        hold_trigger_mask: 0x0000_038f_c0fc_0fc0,
    };
    let hmr = HoldTapProfile {
        id: 1,
        hold_trigger_mask: 0x0000_0070_3f03_f03f,
        ..hml
    };
    assert_eq!(config.hold_tap_profiles[0], hml);
    assert_eq!(config.hold_tap_profiles[1], hmr);
    assert_eq!(config.hold_tap_profile(0), Ok(hml));
    assert_eq!(config.hold_tap_profile(1), Ok(hmr));

    // The masks are exactly the opposite half, written out position by
    // position: right half for `hml`, left half for `hmr`.
    let bits = |ranges: &[core::ops::RangeInclusive<u8>]| {
        ranges
            .iter()
            .flat_map(|range| range.clone())
            .fold(0u64, |mask, position| mask | 1 << position)
    };
    assert_eq!(
        hml.hold_trigger_mask,
        bits(&[6..=11, 18..=23, 30..=35, 39..=41])
    );
    assert_eq!(
        hmr.hold_trigger_mask,
        bits(&[0..=5, 12..=17, 24..=29, 36..=38])
    );
    assert_eq!(hml.hold_trigger_mask & hmr.hold_trigger_mask, 0);
    assert_eq!(
        hml.hold_trigger_mask | hmr.hold_trigger_mask,
        (1 << 42) - 1,
        "together they cover all 42 keys"
    );
}

#[test]
fn factory_config_fills_the_rest_with_safe_defaults() {
    let config = DynamicConfig::corne_default();
    assert_eq!(config, DynamicConfig::default());
    assert_eq!(config.version, PROTOCOL_VERSION);
    assert_eq!(config.key_count, 42);
    assert_eq!(config.power_policy, PowerPolicy::DEFAULT);
    assert_eq!(config.validate(), Ok(()));

    // Layers 4 to 7 are transparent.
    for layer in &config.layers[4..] {
        assert_eq!(layer[..42], [Action::Transparent; 42]);
    }
    // Positions a Corne does not have are inert on every layer.
    for (layer, actions) in config.layers.iter().enumerate() {
        assert_eq!(actions[42..], [Action::NoOp; MAX_KEYS - 42]);
        for key in 42..MAX_KEYS {
            assert_eq!(config.action_at(layer as u8, key as u8), Action::NoOp);
        }
    }
    assert_eq!(config.layers.len(), MAX_LAYERS);

    // Every slot carries its own index.
    for (slot, profile) in config.hold_tap_profiles.iter().enumerate() {
        assert_eq!(usize::from(profile.id), slot);
    }
    for (slot, combo) in config.combos.iter().enumerate() {
        assert_eq!(
            *combo,
            ComboDef {
                id: slot as u8,
                enabled: false,
                layer_mask: ComboDef::ALL_LAYERS,
                timeout_ms: DEFAULT_COMBO_TIMEOUT_MS,
                keys: ComboKeys::new(),
                action: Action::NoOp,
            }
        );
    }
}

// ---------------------------------------------------------------------
// Accessors
// ---------------------------------------------------------------------

#[test]
fn accessors_reject_out_of_range_indices() {
    let config = DynamicConfig::corne_default();

    assert_eq!(config.action_at(0, 1), Action::key(KeyCode::Q));
    assert_eq!(config.action_at(8, 1), Action::NoOp);
    assert_eq!(config.action_at(0, 42), Action::NoOp);
    assert_eq!(config.action_at(255, 255), Action::NoOp);

    let keys = config.layer_keys(1).unwrap();
    assert_eq!(keys.len(), 42);
    assert_eq!(keys.as_slice(), &config.layers[1][..42]);
    assert_eq!(config.layer_keys(7).unwrap().len(), 42);
    assert_eq!(config.layer_keys(8), Err(RpcError::InvalidLayer));

    assert!(config.hold_tap_profile(7).is_ok());
    assert_eq!(config.hold_tap_profile(8), Err(RpcError::InvalidProfileId));

    assert_eq!(config.combo(15).map(|combo| combo.id), Ok(15));
    assert_eq!(config.combo(16).err(), Some(RpcError::InvalidComboId));
}

// ---------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------

#[test]
fn set_key_validates_layer_key_and_action() {
    let mut config = DynamicConfig::corne_default();
    let original = config.clone();
    let action = Action::key(KeyCode::Z);

    for layer in [8, 9, 255] {
        assert_eq!(
            config.set_key(layer, 0, action),
            Err(RpcError::InvalidLayer)
        );
    }
    for key in [42, 63, 64, 255] {
        assert_eq!(
            config.set_key(0, key, action),
            Err(RpcError::InvalidKeyIndex)
        );
    }
    // The layer is checked before the key.
    assert_eq!(config.set_key(8, 42, action), Err(RpcError::InvalidLayer));

    let bad_actions = [
        (Action::MomentaryLayer(8), RpcError::InvalidLayer),
        (Action::ToggleLayer(200), RpcError::InvalidLayer),
        (Action::layer_tap(0, 8, KeyCode::A), RpcError::InvalidLayer),
        (
            Action::layer_tap(8, 1, KeyCode::A),
            RpcError::InvalidProfileId,
        ),
        (
            Action::hold_tap(8, KeyCode::LCTRL, KeyCode::A),
            RpcError::InvalidProfileId,
        ),
        (
            Action::hold_tap(0, KeyCode(0x0100), KeyCode::A),
            RpcError::InvalidParameter,
        ),
        (
            Action::hold_tap(0, KeyCode::LCTRL, KeyCode(0x7FFF)),
            RpcError::InvalidParameter,
        ),
        (Action::key(KeyCode(0x00E8)), RpcError::InvalidParameter),
        (Action::BtSelect(4), RpcError::InvalidParameter),
        (Action::BtDisconnect(4), RpcError::InvalidParameter),
        (Action::BtDisconnect(255), RpcError::InvalidParameter),
    ];
    for (action, error) in bad_actions {
        assert_eq!(validate_action(&action), Err(error), "{action:?}");
        assert_eq!(config.validate_set_key(0, 0, &action), Err(error));
        assert_eq!(config.set_key(0, 0, action), Err(error), "{action:?}");
    }
    assert_eq!(config, original, "rejected requests change nothing");

    // Every kind of action is accepted at the edges of its ranges.
    let good_actions = [
        Action::NoOp,
        Action::Transparent,
        Action::key(KeyCode::NONE),
        Action::key(KeyCode::RGUI),
        Action::key_with_mods(KeyCode::C_PLAY_PAUSE, Modifiers::ALL),
        Action::MomentaryLayer(7),
        Action::ToggleLayer(7),
        Action::hold_tap(7, KeyCode::LCTRL, KeyCode::A),
        Action::layer_tap(7, 7, KeyCode::SPACE),
        Action::BtSelect(3),
        Action::BtDisconnect(3),
        Action::BtClear,
        Action::OutputToggle,
        Action::Bootloader,
        Action::BootloaderOn(Component::Right),
        Action::SleepNow,
    ];
    for (n, action) in good_actions.into_iter().enumerate() {
        let (layer, key) = (7 - (n as u8 % 8), 41 - n as u8);
        assert_eq!(config.set_key(layer, key, action), Ok(()), "{action:?}");
        assert_eq!(config.action_at(layer, key), action);
    }
    assert_eq!(config.validate(), Ok(()));
}

#[test]
fn bt_disconnect_takes_a_profile_slot_like_bt_select() {
    let mut config = DynamicConfig::corne_default();

    // Every BLE host profile slot is accepted, on a key and in a combo.
    for profile in 0..=3u8 {
        let action = Action::BtDisconnect(profile);
        assert_eq!(validate_action(&action), Ok(()));
        assert_eq!(config.validate_set_key(1, profile, &action), Ok(()));
        assert_eq!(config.set_key(1, profile, action), Ok(()));
        assert_eq!(config.action_at(1, profile), action);
    }
    assert_eq!(
        config.set_combo(ComboDef {
            action: Action::BtDisconnect(0),
            ..combo(0, true, &[1, 2])
        }),
        Ok(())
    );
    assert_eq!(config.validate(), Ok(()));

    // Such a config survives flash, one byte per action more than a
    // parameterless one.
    let bytes = encode(&config);
    assert_eq!(DynamicConfig::decode(&bytes), Ok(config.clone()));

    // Slots that do not exist are rejected and change nothing.
    let before = config.clone();
    for profile in [4, 5, 64, 255] {
        let action = Action::BtDisconnect(profile);
        assert_eq!(
            validate_action(&action),
            Err(RpcError::InvalidParameter),
            "profile {profile}"
        );
        assert_eq!(
            config.validate_set_key(0, 0, &action),
            Err(RpcError::InvalidParameter)
        );
        assert_eq!(
            config.set_key(0, 0, action),
            Err(RpcError::InvalidParameter)
        );
        assert_eq!(
            config.set_combo(ComboDef {
                action,
                ..combo(1, true, &[3, 4])
            }),
            Err(RpcError::InvalidParameter)
        );
    }
    assert_eq!(config, before);

    // The whole-config check and a blob read from flash agree.
    let mut stored = config.clone();
    stored.layers[2][7] = Action::BtDisconnect(4);
    assert_eq!(stored.validate(), Err(RpcError::InvalidParameter));
    assert_eq!(
        DynamicConfig::decode(&encode(&stored)),
        Err(ConfigError::Invalid(RpcError::InvalidParameter))
    );
}

#[test]
fn set_hold_tap_profile_validates_the_slot() {
    let mut config = DynamicConfig::corne_default();
    let original = config.clone();
    let profile = HoldTapProfile {
        id: 5,
        flavor: HoldTapFlavor::TapPreferred,
        tapping_term_ms: 180,
        quick_tap_ms: 120,
        require_prior_idle_ms: 100,
        hold_trigger_on_release: false,
        hold_trigger_mask: 0xFFFF_FFFF_FFFF_FFFF,
    };

    for id in [8, 9, 255] {
        let bad = HoldTapProfile { id, ..profile };
        assert_eq!(
            config.validate_hold_tap_profile(&bad),
            Err(RpcError::InvalidProfileId)
        );
        assert_eq!(
            config.set_hold_tap_profile(bad),
            Err(RpcError::InvalidProfileId)
        );
    }
    assert_eq!(config, original);

    assert_eq!(config.set_hold_tap_profile(profile), Ok(()));
    assert_eq!(config.hold_tap_profile(5), Ok(profile));
    // Only that slot changed.
    assert_eq!(config.hold_tap_profiles[0], original.hold_tap_profiles[0]);
    assert_eq!(config.hold_tap_profiles[4], original.hold_tap_profiles[4]);
    assert_eq!(config.validate(), Ok(()));
}

fn combo(id: u8, enabled: bool, keys: &[u8]) -> ComboDef {
    ComboDef {
        id,
        enabled,
        layer_mask: 0b0000_0011,
        timeout_ms: 40,
        keys: ComboKeys::from_slice(keys).unwrap(),
        action: Action::key(KeyCode::ESC),
    }
}

#[test]
fn set_combo_validates_slot_keys_and_action() {
    let mut config = DynamicConfig::corne_default();
    let original = config.clone();

    let bad_combos = [
        (combo(16, true, &[1, 2]), RpcError::InvalidComboId),
        (combo(255, false, &[]), RpcError::InvalidComboId),
        // Enabled combos need at least two keys.
        (combo(0, true, &[]), RpcError::InvalidParameter),
        (combo(0, true, &[1]), RpcError::InvalidParameter),
        // Keys must exist on the board and be distinct.
        (combo(0, true, &[1, 42]), RpcError::InvalidKeyIndex),
        (combo(0, false, &[64]), RpcError::InvalidKeyIndex),
        (combo(0, true, &[1, 2, 1]), RpcError::InvalidParameter),
        (combo(0, false, &[3, 3]), RpcError::InvalidParameter),
        (
            ComboDef {
                action: Action::MomentaryLayer(8),
                ..combo(0, true, &[1, 2])
            },
            RpcError::InvalidLayer,
        ),
        (
            ComboDef {
                action: Action::hold_tap(9, KeyCode::LCTRL, KeyCode::A),
                ..combo(0, true, &[1, 2])
            },
            RpcError::InvalidProfileId,
        ),
    ];
    for (bad, error) in bad_combos {
        assert_eq!(config.validate_combo(&bad), Err(error), "{bad:?}");
        assert_eq!(config.set_combo(bad), Err(error));
    }
    assert_eq!(config, original, "rejected requests change nothing");

    // Two to four keys when enabled; anything up to four when disabled.
    let good_combos = [
        combo(0, true, &[1, 2]),
        combo(1, true, &[1, 2, 3]),
        combo(15, true, &[38, 39, 40, 41]),
        combo(2, false, &[]),
        combo(3, false, &[7]),
    ];
    for good in good_combos {
        assert_eq!(config.set_combo(good.clone()), Ok(()), "{good:?}");
        assert_eq!(config.combo(good.id), Ok(&good));
    }
    assert_eq!(config.validate(), Ok(()));
}

#[test]
fn power_policy_tx_power_must_be_an_nrf52840_level() {
    let config = DynamicConfig::corne_default();
    assert_eq!(
        ALLOWED_TX_POWER_DBM,
        [-40, -20, -16, -12, -8, -4, 0, 2, 3, 4, 5, 6, 7, 8]
    );

    for dbm in i8::MIN..=i8::MAX {
        let expected = if ALLOWED_TX_POWER_DBM.contains(&dbm) {
            Ok(())
        } else {
            Err(RpcError::InvalidParameter)
        };
        let split = PowerPolicy {
            split_tx_power_dbm: dbm,
            ..PowerPolicy::DEFAULT
        };
        let host = PowerPolicy {
            host_tx_power_dbm: dbm,
            ..PowerPolicy::DEFAULT
        };
        assert_eq!(validate_power_policy(&split), expected, "split {dbm} dBm");
        assert_eq!(validate_power_policy(&host), expected, "host {dbm} dBm");
        assert_eq!(config.validate_power_policy(&host), expected);
    }
}

#[test]
fn power_policy_ranges_are_enforced() {
    let default = PowerPolicy::DEFAULT;
    assert_eq!(validate_power_policy(&default), Ok(()));

    let accepted = [
        PowerPolicy {
            short_idle_subrate: 1,
            deep_idle_subrate: 500,
            ..default
        },
        PowerPolicy {
            short_idle_subrate: 500,
            deep_idle_subrate: 1,
            ..default
        },
        // Sleep disabled: `deep_idle_ms` has no upper limit.
        PowerPolicy {
            sleep_timeout_ms: 0,
            ..default
        },
        PowerPolicy {
            short_idle_ms: 0,
            deep_idle_ms: u32::MAX,
            sleep_timeout_ms: 0,
            ..default
        },
        PowerPolicy {
            short_idle_ms: 1,
            deep_idle_ms: 2,
            sleep_timeout_ms: 3,
            ..default
        },
        // A disabled tier takes no part in the order.
        PowerPolicy {
            deep_idle_ms: 0,
            ..default
        },
        PowerPolicy {
            short_idle_ms: 0,
            deep_idle_ms: 0,
            ..default
        },
        PowerPolicy {
            debounce_press_ms: 0,
            debounce_release_ms: 0,
            ..default
        },
        PowerPolicy {
            debounce_press_ms: 50,
            debounce_release_ms: 100,
            ..default
        },
        PowerPolicy {
            battery_report_interval_s: 10,
            ..default
        },
        PowerPolicy {
            battery_report_interval_s: u16::MAX,
            ..default
        },
    ];
    for policy in accepted {
        assert_eq!(validate_power_policy(&policy), Ok(()), "{policy:?}");
    }

    let rejected = [
        PowerPolicy {
            short_idle_subrate: 0,
            ..default
        },
        PowerPolicy {
            short_idle_subrate: 501,
            ..default
        },
        PowerPolicy {
            deep_idle_subrate: 0,
            ..default
        },
        PowerPolicy {
            deep_idle_subrate: 501,
            ..default
        },
        // short_idle_ms < deep_idle_ms
        PowerPolicy {
            short_idle_ms: default.deep_idle_ms,
            ..default
        },
        PowerPolicy {
            short_idle_ms: default.deep_idle_ms + 1,
            ..default
        },
        PowerPolicy {
            short_idle_ms: 5_000,
            deep_idle_ms: 5_000,
            sleep_timeout_ms: 0,
            ..default
        },
        // short_idle_ms < sleep_timeout_ms with deep idle disabled
        PowerPolicy {
            deep_idle_ms: 0,
            sleep_timeout_ms: default.short_idle_ms,
            ..default
        },
        // deep_idle_ms < sleep_timeout_ms when sleep is enabled
        PowerPolicy {
            sleep_timeout_ms: default.deep_idle_ms,
            ..default
        },
        PowerPolicy {
            sleep_timeout_ms: 1,
            ..default
        },
        PowerPolicy {
            debounce_press_ms: 51,
            ..default
        },
        PowerPolicy {
            debounce_release_ms: 101,
            ..default
        },
        PowerPolicy {
            battery_report_interval_s: 9,
            ..default
        },
        PowerPolicy {
            battery_report_interval_s: 0,
            ..default
        },
    ];
    let mut config = DynamicConfig::corne_default();
    for policy in rejected {
        assert_eq!(
            validate_power_policy(&policy),
            Err(RpcError::InvalidParameter),
            "{policy:?}"
        );
        assert_eq!(
            config.set_power_policy(policy),
            Err(RpcError::InvalidParameter)
        );
        assert_eq!(config.power_policy, default, "unchanged on error");
    }

    let policy = accepted[2];
    assert_eq!(config.set_power_policy(policy), Ok(()));
    assert_eq!(config.power_policy, policy);
}

#[test]
fn validate_checks_the_whole_config() {
    let valid = DynamicConfig::corne_default();

    type Break = fn(&mut DynamicConfig);
    let cases: [(Break, RpcError); 14] = [
        (|c| c.version = 2, RpcError::InvalidParameter),
        (|c| c.key_count = 0, RpcError::InvalidParameter),
        (|c| c.key_count = 65, RpcError::InvalidParameter),
        // Fewer keys than the layers use.
        (|c| c.key_count = 41, RpcError::InvalidParameter),
        (
            |c| c.layers[7][41] = Action::MomentaryLayer(8),
            RpcError::InvalidLayer,
        ),
        (
            |c| c.layers[0][42] = Action::key(KeyCode::A),
            RpcError::InvalidParameter,
        ),
        (
            |c| c.hold_tap_profiles[3].id = 4,
            RpcError::InvalidParameter,
        ),
        (|c| c.combos[3].id = 2, RpcError::InvalidParameter),
        (|c| c.combos[3].enabled = true, RpcError::InvalidParameter),
        (
            |c| c.power_policy.split_tx_power_dbm = 1,
            RpcError::InvalidParameter,
        ),
        (|c| c.display.brightness_pct = 0, RpcError::InvalidParameter),
        (
            |c| c.display.brightness_pct = 101,
            RpcError::InvalidParameter,
        ),
        (
            |c| c.display.host_names[4] = "Tab\t".try_into().unwrap(),
            RpcError::InvalidParameter,
        ),
        (
            |c| c.display.layer_names[7] = "Caf\u{e9}".try_into().unwrap(),
            RpcError::InvalidParameter,
        ),
    ];
    for (n, (break_it, error)) in cases.into_iter().enumerate() {
        let mut config = valid.clone();
        break_it(&mut config);
        assert_eq!(config.validate(), Err(error), "case {n}");
    }
}

#[test]
fn display_accepts_the_full_printable_range() {
    let mut config = DynamicConfig::corne_default();
    config.display.brightness_pct = 1;
    config.display.off_after_min = 0;
    config.display.host_names[0] = " ~Mac".try_into().unwrap();
    assert_eq!(config.validate(), Ok(()));
    config.display.brightness_pct = 100;
    assert_eq!(config.validate(), Ok(()));
}

#[test]
fn used_layers_ends_at_the_highest_layer_with_a_key() {
    let mut config = DynamicConfig::corne_default();
    // Positions past key_count hold NoOp and must not count.
    assert_eq!(config.used_layers(), 4);
    config.layers[6][41] = Action::NoOp;
    assert_eq!(config.used_layers(), 7);
    config.layers = [[Action::Transparent; MAX_KEYS]; MAX_LAYERS];
    assert_eq!(config.used_layers(), 1);
}

// ---------------------------------------------------------------------
// Flash encoding
// ---------------------------------------------------------------------

#[test]
fn dongle_power_follows_the_same_rules() {
    let off = DonglePower::DEFAULT;
    assert_eq!(validate_dongle_power(&off), Ok(()));
    let sleep_only = DonglePower {
        sleep_timeout_ms: 60_000,
        ..off
    };
    assert_eq!(validate_dongle_power(&sleep_only), Ok(()));

    for power in [
        DonglePower {
            short_idle_ms: 60_000,
            ..sleep_only
        },
        DonglePower {
            short_idle_ms: 2,
            deep_idle_ms: 1,
            ..off
        },
        DonglePower {
            short_idle_subrate: 0,
            ..off
        },
        DonglePower {
            deep_idle_subrate: 501,
            ..off
        },
    ] {
        let config = DynamicConfig {
            dongle_power: power,
            ..DynamicConfig::corne_default()
        };
        assert_eq!(
            validate_dongle_power(&power),
            Err(RpcError::InvalidParameter)
        );
        assert_eq!(config.validate(), Err(RpcError::InvalidParameter));
    }
}

#[test]
fn separately_stored_settings_stay_out_of_the_config_blob() {
    let mut config = DynamicConfig::corne_default();
    config.display.screen = 0;
    config.dongle_power.deep_idle_ms = 1;
    let bytes = encode(&config);
    assert_eq!(bytes.len(), DynamicConfig::CORNE_DEFAULT_ENCODED_LEN);
    assert_eq!(
        DynamicConfig::decode(&bytes).unwrap(),
        DynamicConfig::corne_default()
    );
}

/// The 32 KB `sequential-storage` partition.
const FLASH_PARTITION_LEN: usize = 32 * 1024;

/// One flash page of the nRF52840.
const FLASH_PAGE_LEN: usize = 4096;

fn encode(config: &DynamicConfig) -> Vec<u8> {
    let mut buf = [0u8; DynamicConfig::MAX_ENCODED_LEN];
    config.encode(&mut buf).unwrap().to_vec()
}

#[test]
fn factory_config_round_trips_and_is_far_below_the_flash_budget() {
    let config = DynamicConfig::corne_default();
    let bytes = encode(&config);

    assert_eq!(bytes.len(), DynamicConfig::CORNE_DEFAULT_ENCODED_LEN);
    // Well within the partition: less than a twentieth of it, and less than
    // a quarter of a single page.
    assert!(bytes.len() * 20 < FLASH_PARTITION_LEN, "{}", bytes.len());
    assert!(bytes.len() * 4 < FLASH_PAGE_LEN);
    assert!(bytes.len() <= DynamicConfig::max_encoded_len(42));

    assert_eq!(DynamicConfig::decode(&bytes), Ok(config));
}

#[test]
fn encoded_size_bounds_are_exact() {
    assert_eq!(DynamicConfig::max_encoded_len(42), 3_912);
    assert_eq!(DynamicConfig::max_encoded_len(64), 5_672);
    assert_eq!(DynamicConfig::max_encoded_len(255), 5_672);
    assert_eq!(DynamicConfig::MAX_ENCODED_LEN, 5_672);
    // Even the largest possible config fits the partition several times,
    // and any 42-key config fits one page.
    const {
        assert!(DynamicConfig::MAX_ENCODED_LEN * 4 < FLASH_PARTITION_LEN);
        assert!(DynamicConfig::max_encoded_len(42) < FLASH_PAGE_LEN);
    }

    // Every field at its widest encoding. Not a valid config (the version
    // and subrates are out of range), but nothing can encode larger.
    let widest_action = Action::HoldTap {
        profile_id: u8::MAX,
        hold_code: KeyCode(u16::MAX),
        hold_mods: Modifiers::ALL,
        tap_code: KeyCode(u16::MAX),
        tap_mods: Modifiers::ALL,
    };
    for key_count in [42u8, 64] {
        let mut layers = [[Action::NoOp; MAX_KEYS]; MAX_LAYERS];
        for layer in &mut layers {
            layer[..usize::from(key_count)].fill(widest_action);
        }
        let config = DynamicConfig {
            dongle_power: DonglePower::DEFAULT,
            version: u16::MAX,
            key_count,
            layers,
            hold_tap_profiles: core::array::from_fn(|_| HoldTapProfile {
                id: u8::MAX,
                flavor: HoldTapFlavor::TapPreferred,
                tapping_term_ms: u16::MAX,
                quick_tap_ms: u16::MAX,
                require_prior_idle_ms: u16::MAX,
                hold_trigger_on_release: true,
                hold_trigger_mask: u64::MAX,
            }),
            combos: core::array::from_fn(|_| ComboDef {
                id: u8::MAX,
                enabled: true,
                layer_mask: u8::MAX,
                timeout_ms: u16::MAX,
                keys: ComboKeys::from_slice(&[u8::MAX; 4]).unwrap(),
                action: widest_action,
            }),
            power_policy: PowerPolicy {
                short_idle_ms: u32::MAX,
                deep_idle_ms: u32::MAX,
                sleep_timeout_ms: u32::MAX,
                short_idle_subrate: u16::MAX,
                deep_idle_subrate: u16::MAX,
                split_tx_power_dbm: i8::MIN,
                host_tx_power_dbm: i8::MIN,
                battery_report_interval_s: u16::MAX,
                debounce_press_ms: u8::MAX,
                debounce_release_ms: u8::MAX,
            },
            display: Default::default(),
        };
        assert_eq!(
            encode(&config).len(),
            DynamicConfig::max_encoded_len(key_count),
            "{key_count} keys"
        );
    }
}

#[test]
fn heavily_customized_config_round_trips() {
    let mut config = DynamicConfig::corne_default();
    // Fill every key of every layer with hold-taps on consumer keys, the
    // largest valid action.
    for layer in 0..MAX_LAYERS as u8 {
        for key in 0..42 {
            let action = Action::HoldTap {
                profile_id: 7,
                hold_code: KeyCode::C_PLAY_PAUSE,
                hold_mods: Modifiers::ALL,
                tap_code: KeyCode::C_VOL_UP,
                tap_mods: Modifiers::ALL,
            };
            config.set_key(layer, key, action).unwrap();
        }
    }
    for id in 0..MAX_HOLD_TAP_PROFILES as u8 {
        config
            .set_hold_tap_profile(HoldTapProfile {
                id,
                flavor: HoldTapFlavor::TapPreferred,
                tapping_term_ms: u16::MAX,
                quick_tap_ms: u16::MAX,
                require_prior_idle_ms: u16::MAX,
                hold_trigger_on_release: true,
                hold_trigger_mask: u64::MAX,
            })
            .unwrap();
    }
    for id in 0..MAX_COMBOS as u8 {
        config
            .set_combo(ComboDef {
                id,
                enabled: true,
                layer_mask: ComboDef::ALL_LAYERS,
                timeout_ms: u16::MAX,
                keys: ComboKeys::from_slice(&[38, 39, 40, 41]).unwrap(),
                action: Action::layer_tap(7, 7, KeyCode::C_MUTE),
            })
            .unwrap();
    }
    config
        .set_power_policy(PowerPolicy {
            short_idle_ms: u32::MAX - 2,
            deep_idle_ms: u32::MAX - 1,
            sleep_timeout_ms: u32::MAX,
            short_idle_subrate: 500,
            deep_idle_subrate: 500,
            split_tx_power_dbm: -40,
            host_tx_power_dbm: -40,
            battery_report_interval_s: u16::MAX,
            debounce_press_ms: 50,
            debounce_release_ms: 100,
        })
        .unwrap();

    let bytes = encode(&config);
    assert!(bytes.len() <= DynamicConfig::max_encoded_len(42));
    assert!(bytes.len() > 3_800, "close to the bound: {}", bytes.len());
    assert!(bytes.len() < FLASH_PAGE_LEN);
    assert_eq!(DynamicConfig::decode(&bytes), Ok(config));
}

#[test]
fn trailing_no_ops_are_trimmed_and_restored() {
    let mut config = DynamicConfig::corne_default();
    let full = encode(&config).len();

    // The last two keys of a layer become NoOp: two bytes fewer.
    config.set_key(3, 41, Action::NoOp).unwrap();
    config.set_key(3, 40, Action::NoOp).unwrap();
    let bytes = encode(&config);
    assert_eq!(bytes.len(), full - 2);
    assert_eq!(DynamicConfig::decode(&bytes), Ok(config.clone()));

    // A NoOp in the middle is kept in place.
    config.set_key(3, 10, Action::NoOp).unwrap();
    let bytes = encode(&config);
    assert_eq!(bytes.len(), full - 2);
    assert_eq!(DynamicConfig::decode(&bytes), Ok(config.clone()));

    // A layer of nothing but NoOp is a single length byte.
    for key in 0..42 {
        config.set_key(4, key, Action::NoOp).unwrap();
    }
    let bytes = encode(&config);
    assert_eq!(bytes.len(), full - 2 - 42);
    assert_eq!(DynamicConfig::decode(&bytes), Ok(config));
}

#[test]
fn encode_reports_a_buffer_that_is_too_small() {
    let config = DynamicConfig::corne_default();
    let len = DynamicConfig::CORNE_DEFAULT_ENCODED_LEN;

    let mut exact = vec![0u8; len];
    assert_eq!(config.encode(&mut exact).map(|bytes| bytes.len()), Ok(len));

    let mut short = vec![0u8; len - 1];
    assert_eq!(
        config.encode(&mut short).err(),
        Some(CodecError::BufferTooSmall)
    );
    assert_eq!(
        config.encode(&mut []).err(),
        Some(CodecError::BufferTooSmall)
    );
}

#[test]
fn decode_rejects_other_versions_before_parsing_the_rest() {
    let mut bytes = encode(&DynamicConfig::corne_default());
    assert_eq!(bytes[0], PROTOCOL_VERSION as u8);

    bytes[0] = 2;
    assert_eq!(
        DynamicConfig::decode(&bytes),
        Err(ConfigError::VersionMismatch { found: 2 })
    );
    // Even if nothing else of the blob makes sense.
    assert_eq!(
        DynamicConfig::decode(&[0x07, 0xFF, 0xFF, 0xFF]),
        Err(ConfigError::VersionMismatch { found: 7 })
    );
    // Erased flash reads as 0xFF: not a version at all.
    assert!(matches!(
        DynamicConfig::decode(&[0xFF; 64]),
        Err(ConfigError::Codec(_))
    ));
}

#[test]
fn decode_rejects_damaged_blobs() {
    let bytes = encode(&DynamicConfig::corne_default());

    assert_eq!(
        DynamicConfig::decode(&[]),
        Err(ConfigError::Codec(CodecError::UnexpectedEnd))
    );
    // Every possible truncation.
    for len in 1..bytes.len() {
        assert_eq!(
            DynamicConfig::decode(&bytes[..len]),
            Err(ConfigError::Codec(CodecError::UnexpectedEnd)),
            "truncated to {len} bytes"
        );
    }

    let mut longer = bytes.clone();
    longer.push(0);
    assert_eq!(
        DynamicConfig::decode(&longer),
        Err(ConfigError::Codec(CodecError::TrailingBytes))
    );

    // A layer that claims more actions than a layer can hold.
    let mut oversized = vec![PROTOCOL_VERSION as u8, 42, 65];
    oversized.extend([0u8; 65]);
    oversized.extend(&bytes[2..]);
    assert!(matches!(
        DynamicConfig::decode(&oversized),
        Err(ConfigError::Codec(_))
    ));
}

#[test]
fn decode_rejects_blobs_that_fail_validation() {
    let mut config = DynamicConfig::corne_default();
    config.power_policy.host_tx_power_dbm = 1;
    assert_eq!(
        DynamicConfig::decode(&encode(&config)),
        Err(ConfigError::Invalid(RpcError::InvalidParameter))
    );

    let mut config = DynamicConfig::corne_default();
    config.layers[2][0] = Action::ToggleLayer(9);
    assert_eq!(
        DynamicConfig::decode(&encode(&config)),
        Err(ConfigError::Invalid(RpcError::InvalidLayer))
    );

    // An action on a key the board does not have.
    let mut config = DynamicConfig::corne_default();
    config.layers[0][50] = Action::key(KeyCode::A);
    assert_eq!(
        DynamicConfig::decode(&encode(&config)),
        Err(ConfigError::Invalid(RpcError::InvalidParameter))
    );
}

#[test]
fn config_error_messages_name_the_problem() {
    assert_eq!(
        ConfigError::Codec(CodecError::UnexpectedEnd).to_string(),
        std::format!("stored config is malformed: {}", CodecError::UnexpectedEnd)
    );
    assert_eq!(
        ConfigError::VersionMismatch { found: 9 }.to_string(),
        "stored config has version 9, expected 1"
    );
    assert_eq!(
        ConfigError::Invalid(RpcError::InvalidLayer).to_string(),
        "stored config is invalid: invalid layer"
    );
}

#[test]
fn combos_need_a_timeout() {
    let mut config = DynamicConfig::corne_default();
    let original = config.clone();
    for enabled in [true, false] {
        let zero = ComboDef {
            timeout_ms: 0,
            ..combo(0, enabled, &[1, 2])
        };
        assert_eq!(
            config.validate_combo(&zero),
            Err(RpcError::InvalidParameter)
        );
        assert_eq!(config.set_combo(zero), Err(RpcError::InvalidParameter));
    }
    assert_eq!(config, original);
    assert_eq!(
        config.set_combo(ComboDef {
            timeout_ms: 1,
            ..combo(0, true, &[1, 2])
        }),
        Ok(())
    );

    // A stored config with such a combo falls back like any invalid one.
    let mut stored = DynamicConfig::corne_default();
    stored.combos[5].timeout_ms = 0;
    assert_eq!(
        DynamicConfig::decode(&encode(&stored)),
        Err(ConfigError::Invalid(RpcError::InvalidParameter))
    );
}

#[test]
fn reset_to_default_restores_every_field() {
    let mut config = DynamicConfig::corne_default();
    for layer in &mut config.layers {
        layer.fill(Action::key(KeyCode::A));
    }
    config.key_count = 7;
    config.version = PROTOCOL_VERSION.wrapping_add(1);
    config.hold_tap_profiles[3].tapping_term_ms = 1;
    config.combos[2] = combo(2, true, &[1, 2]);
    config.power_policy.debounce_press_ms = 9;
    config.display.brightness_pct = config.display.brightness_pct.wrapping_add(1);
    config.dongle_power.sleep_timeout_ms = config.dongle_power.sleep_timeout_ms.wrapping_add(1);
    config.reset_to_default();
    assert_eq!(config, DynamicConfig::corne_default());
}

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
}

/// Mostly valid actions, with the invalid ones `validate_action` rejects.
fn random_action(rng: &mut Rng) -> Action {
    match rng.below(12) {
        0 => Action::NoOp,
        1 => Action::Transparent,
        2 => Action::MomentaryLayer(rng.below(10) as u8),
        3 => Action::ToggleLayer(rng.below(10) as u8),
        4 => Action::hold_tap(rng.below(10) as u8, KeyCode::LCTRL, KeyCode::A),
        5 => Action::layer_tap(rng.below(10) as u8, rng.below(10) as u8, KeyCode::B),
        6 => Action::BtSelect(rng.below(6) as u8),
        7 => Action::BootloaderOn(Component::Right),
        8 => Action::Key {
            code: KeyCode(rng.next() as u16),
            mods: Modifiers::from_bits(rng.next() as u8),
        },
        _ => Action::key(KeyCode::keyboard(0x04 + rng.below(30) as u8)),
    }
}

/// A config that may break any rule `validate` checks.
fn random_config(rng: &mut Rng) -> DynamicConfig {
    let mut config = DynamicConfig::corne_default();
    config.key_count = match rng.below(10) {
        0 => 0,
        1 => 65,
        2 => rng.below(64) as u8 + 1,
        _ => 42,
    };
    for layer in &mut config.layers {
        if rng.chance(50) {
            continue;
        }
        for _ in 0..rng.below(8) {
            let key = if rng.chance(90) {
                rng.below(42)
            } else {
                rng.below(MAX_KEYS as u64)
            };
            layer[key as usize] = random_action(rng);
        }
    }
    for profile in &mut config.hold_tap_profiles {
        if rng.chance(10) {
            profile.id = rng.below(10) as u8;
        }
        profile.tapping_term_ms = rng.next() as u16;
    }
    for combo in &mut config.combos {
        if rng.chance(30) {
            let len = rng.below(5) as usize;
            let keys: Vec<u8> = (0..len).map(|_| rng.below(45) as u8).collect();
            combo.keys = ComboKeys::from_slice(&keys).unwrap();
            combo.enabled = rng.chance(70);
            combo.timeout_ms = if rng.chance(10) { 0 } else { rng.next() as u16 };
            combo.action = random_action(rng);
        }
        if rng.chance(3) {
            combo.id = rng.below(20) as u8;
        }
    }
    if rng.chance(10) {
        config.power_policy.host_tx_power_dbm = rng.next() as i8;
    }
    if rng.chance(10) {
        config.power_policy.debounce_press_ms = rng.next() as u8;
    }
    config
}

/// `config` with everything `validate` rejects put back to the factory
/// value.
fn repaired(mut config: DynamicConfig) -> DynamicConfig {
    let factory = DynamicConfig::corne_default();
    if config.key_count == 0 || usize::from(config.key_count) > MAX_KEYS {
        config.key_count = factory.key_count;
    }
    for layer in &mut config.layers {
        for (key, action) in layer.iter_mut().enumerate() {
            if key >= usize::from(config.key_count) || validate_action(action).is_err() {
                *action = Action::NoOp;
            }
        }
    }
    for (slot, profile) in config.hold_tap_profiles.iter_mut().enumerate() {
        profile.id = slot as u8;
    }
    for (slot, combo) in config.combos.iter_mut().enumerate() {
        combo.id = slot as u8;
    }
    for slot in 0..MAX_COMBOS {
        if config.validate_combo(&config.combos[slot]).is_err() {
            config.combos[slot] = factory.combos[slot].clone();
        }
    }
    if validate_power_policy(&config.power_policy).is_err() {
        config.power_policy = PowerPolicy::DEFAULT;
    }
    assert_eq!(config.validate(), Ok(()));
    config
}

/// The blob of a random config, possibly invalid or damaged.
fn random_blob(rng: &mut Rng) -> Vec<u8> {
    let config = random_config(rng);
    let mut bytes = encode(&if rng.chance(50) {
        repaired(config)
    } else {
        config
    });
    match rng.below(10) {
        0 => {
            let len = rng.below(bytes.len() as u64 + 1) as usize;
            bytes.truncate(len);
        }
        1 => bytes.extend((0..rng.below(4) + 1).map(|_| rng.next() as u8)),
        2 | 3 => {
            for _ in 0..rng.below(4) + 1 {
                let at = rng.below(bytes.len() as u64) as usize;
                bytes[at] = if rng.chance(50) {
                    rng.next() as u8
                } else {
                    bytes[at] ^ 1 << rng.below(8)
                };
            }
        }
        4 => {
            let at = rng.below(bytes.len() as u64) as usize;
            bytes.remove(at);
        }
        _ => {}
    }
    bytes
}

/// `decode_from` as it was before it streamed the layers: decode a whole
/// second config, validate it, then move it in.
fn reference_decode_from(config: &mut DynamicConfig, bytes: &[u8]) -> Result<(), ConfigError> {
    let (found, _) = postcard::take_from_bytes::<u16>(bytes)
        .map_err(|error| ConfigError::Codec(error.into()))?;
    if found != PROTOCOL_VERSION {
        return Err(ConfigError::VersionMismatch { found });
    }
    let (decoded, rest) = postcard::take_from_bytes::<DynamicConfig>(bytes)
        .map_err(|error| ConfigError::Codec(error.into()))?;
    if !rest.is_empty() {
        return Err(ConfigError::Codec(CodecError::TrailingBytes));
    }
    decoded.validate().map_err(ConfigError::Invalid)?;
    *config = decoded;
    Ok(())
}

#[test]
fn streaming_decode_matches_decoding_a_whole_config() {
    let mut rng = Rng(0x5EED_CAFE);
    let (mut accepted, mut rejected) = (0, 0);
    for case in 0..20_000 {
        let bytes = random_blob(&mut rng);
        let mut start = random_config(&mut rng);
        start.display.brightness_pct = rng.next() as u8;
        start.dongle_power.sleep_timeout_ms = rng.next() as u32;
        let mut streamed = start.clone();
        let mut whole = start.clone();
        let result = streamed.decode_from(&bytes);
        assert_eq!(
            result,
            reference_decode_from(&mut whole, &bytes),
            "case {case}"
        );
        assert_eq!(streamed, whole, "case {case}");
        if result.is_ok() {
            accepted += 1;
        } else {
            assert_eq!(streamed, start, "case {case}: an error changes nothing");
            rejected += 1;
        }
    }
    assert!(
        accepted > 1_000 && rejected > 1_000,
        "{accepted} / {rejected}"
    );
}
