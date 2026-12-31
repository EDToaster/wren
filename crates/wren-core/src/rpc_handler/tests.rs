//! Tests of the RPC request handler.

use wren_protocol::{
    Action, BATTERY_UNKNOWN, ComboDef, ComboKeys, Component, Components, DeviceInfo,
    DisplaySettings, DonglePower, HoldTapFlavor, HoldTapProfile, KeyCode, LiveStatus,
    MAX_RPC_PAYLOAD, Modifiers, OutputMode, PowerPolicy, PowerState, RpcError, RpcRequest,
    RpcResponse, decode_rpc_response, encode_rpc_request,
};

use super::{
    RpcRuntimeState, RpcSideEffect, encode_response_or_error, handle_rpc_payload,
    handle_rpc_request,
};
use crate::config::DynamicConfig;

fn setup() -> (DynamicConfig, RpcRuntimeState) {
    (
        DynamicConfig::corne_default(),
        RpcRuntimeState::new(1, 2, 3, true),
    )
}

/// Asserts that `req` is rejected with `error` and changes nothing.
#[track_caller]
fn assert_rejected(req: RpcRequest, error: RpcError) {
    let (mut config, mut state) = setup();
    // Start dirty with a customized config, so "unchanged" is meaningful.
    config.set_key(0, 0, Action::key(KeyCode::Z)).unwrap();
    state.status.config_dirty = true;
    let (config_before, state_before) = (config.clone(), state);

    let (response, effect) = handle_rpc_request(req, &mut config, &mut state);

    assert_eq!(response, RpcResponse::Error(error));
    assert_eq!(effect, RpcSideEffect::None);
    assert_eq!(config, config_before);
    assert_eq!(state, state_before);
}

// ---------------------------------------------------------------------
// Read-only requests
// ---------------------------------------------------------------------

#[test]
fn diagnostics_distinguish_unsupported_from_a_real_snapshot() {
    assert_rejected(RpcRequest::GetDiagnostics, RpcError::Unsupported);
    let (mut config, mut state) = setup();
    let diag = wren_protocol::LinkDiagnostics {
        matrix_wakes: 500,
        ..Default::default()
    };
    state.diagnostics = Some(diag);
    assert_eq!(
        handle_rpc_request(RpcRequest::GetDiagnostics, &mut config, &mut state),
        (RpcResponse::Diagnostics(diag), RpcSideEffect::None)
    );
}

#[test]
fn reconnect_diagnostics_distinguish_unsupported_from_a_real_snapshot() {
    assert_rejected(RpcRequest::GetReconnectDiagnostics, RpcError::Unsupported);
    let (mut config, mut state) = setup();
    let reconnect = wren_protocol::ReconnectDiagnostics {
        woke_from_off: true,
        connect_ms: 250,
        ..Default::default()
    };
    state.reconnect = Some(reconnect);
    assert_eq!(
        handle_rpc_request(RpcRequest::GetReconnectDiagnostics, &mut config, &mut state),
        (
            RpcResponse::ReconnectDiagnostics(reconnect),
            RpcSideEffect::None
        )
    );
}

#[test]
fn ping_echoes_its_value() {
    let (mut config, mut state) = setup();
    let before = (config.clone(), state);
    for value in [0, 1, 0xDEAD_BEEF, u32::MAX] {
        assert_eq!(
            handle_rpc_request(RpcRequest::Ping(value), &mut config, &mut state),
            (RpcResponse::Pong(value), RpcSideEffect::None)
        );
    }
    assert_eq!((config, state), before);
}

#[test]
fn device_info_describes_the_firmware_and_the_board() {
    let (mut config, mut state) = setup();
    let expected = DeviceInfo {
        protocol_version: 1,
        firmware_major: 1,
        firmware_minor: 2,
        firmware_patch: 3,
        key_count: 42,
        layer_count: 8,
        hold_tap_profile_count: 8,
        combo_count: 16,
        has_rc_clock: true,
    };
    assert_eq!(
        handle_rpc_request(RpcRequest::GetDeviceInfo, &mut config, &mut state),
        (RpcResponse::DeviceInfo(expected), RpcSideEffect::None)
    );
    assert_eq!(state.device_info(&config), expected);

    let mut other = RpcRuntimeState::new(0, 9, 0, false);
    config.key_count = 36;
    assert_eq!(
        handle_rpc_request(RpcRequest::GetDeviceInfo, &mut config, &mut other).0,
        RpcResponse::DeviceInfo(DeviceInfo {
            firmware_major: 0,
            firmware_minor: 9,
            firmware_patch: 0,
            key_count: 36,
            has_rc_clock: false,
            ..expected
        })
    );
}

#[test]
fn new_state_reports_a_freshly_booted_keyboard() {
    let state = RpcRuntimeState::new(0, 1, 0, false);
    assert_eq!(
        state.status,
        LiveStatus {
            power_state: PowerState::Active,
            output_mode: OutputMode::Auto,
            usb_connected: false,
            ble_connected: false,
            active_bt_profile: 0,
            split_connected: false,
            active_layer_mask: 0b0000_0001,
            central_battery_pct: BATTERY_UNKNOWN,
            peripheral_battery_pct: BATTERY_UNKNOWN,
            split_subrate_factor: 1,
            config_dirty: false,
        }
    );
}

#[test]
fn battery_status_keeps_voltage_even_when_charge_is_unknown() {
    let (mut config, mut state) = setup();
    let status = state.status;
    for left in [0, 4187] {
        state.central_battery_mv = left;
        let before = state;
        assert_eq!(
            handle_rpc_request(RpcRequest::GetStatusWithBattery, &mut config, &mut state),
            (
                RpcResponse::StatusWithBattery {
                    status,
                    central_battery_mv: left,
                    peripheral_battery_mv: 0,
                },
                RpcSideEffect::None
            )
        );
        assert_eq!(state, before);
    }
}

#[test]
fn status_returns_what_the_firmware_last_stored() {
    let (mut config, mut state) = setup();
    state.status = LiveStatus {
        power_state: PowerState::DeepIdle,
        output_mode: OutputMode::Ble,
        usb_connected: true,
        ble_connected: true,
        active_bt_profile: 2,
        split_connected: true,
        active_layer_mask: 0b0000_0101,
        central_battery_pct: 87,
        peripheral_battery_pct: 54,
        split_subrate_factor: 16,
        config_dirty: true,
    };
    let status = state.status;
    assert_eq!(
        handle_rpc_request(RpcRequest::GetStatus, &mut config, &mut state),
        (RpcResponse::Status(status), RpcSideEffect::None)
    );
    state.central_battery_mv = 4021;
    state.peripheral_battery_mv = 3812;
    assert_eq!(
        handle_rpc_request(RpcRequest::GetStatusWithBattery, &mut config, &mut state),
        (
            RpcResponse::StatusWithBattery {
                status,
                central_battery_mv: 4021,
                peripheral_battery_mv: 3812,
            },
            RpcSideEffect::None
        )
    );
    assert_eq!(state.status, status);
}

#[test]
fn get_layer_returns_every_key_of_the_board() {
    let (mut config, mut state) = setup();
    let before = (config.clone(), state);

    for layer in 0..8u8 {
        let (response, effect) =
            handle_rpc_request(RpcRequest::GetLayer { layer }, &mut config, &mut state);
        let RpcResponse::Layer {
            layer: echoed,
            keys,
        } = response
        else {
            panic!("layer {layer}: {response:?}");
        };
        assert_eq!(effect, RpcSideEffect::None);
        assert_eq!(echoed, layer);
        assert_eq!(keys.as_slice(), &config.layers[usize::from(layer)][..42]);
    }
    assert_eq!((config, state), before);

    assert_rejected(RpcRequest::GetLayer { layer: 8 }, RpcError::InvalidLayer);
    assert_rejected(RpcRequest::GetLayer { layer: 255 }, RpcError::InvalidLayer);
}

#[test]
fn get_hold_tap_profile_combo_and_power_policy() {
    let (mut config, mut state) = setup();
    let before = (config.clone(), state);

    for id in 0..8u8 {
        assert_eq!(
            handle_rpc_request(
                RpcRequest::GetHoldTapProfile { id },
                &mut config,
                &mut state
            ),
            (
                RpcResponse::HoldTapProfile(config.hold_tap_profiles[usize::from(id)]),
                RpcSideEffect::None
            )
        );
    }
    for id in 0..16u8 {
        assert_eq!(
            handle_rpc_request(RpcRequest::GetCombo { id }, &mut config, &mut state),
            (
                RpcResponse::Combo(config.combos[usize::from(id)].clone()),
                RpcSideEffect::None
            )
        );
    }
    assert_eq!(
        handle_rpc_request(RpcRequest::GetPowerPolicy, &mut config, &mut state),
        (
            RpcResponse::PowerPolicy(PowerPolicy::DEFAULT),
            RpcSideEffect::None
        )
    );
    assert_eq!((config, state), before);

    assert_rejected(
        RpcRequest::GetHoldTapProfile { id: 8 },
        RpcError::InvalidProfileId,
    );
    assert_rejected(RpcRequest::GetCombo { id: 16 }, RpcError::InvalidComboId);
}

// ---------------------------------------------------------------------
// Edits
// ---------------------------------------------------------------------

#[test]
fn set_key_edits_ram_and_marks_the_config_dirty() {
    let (mut config, mut state) = setup();
    let action = Action::key_with_mods(KeyCode::N1, Modifiers::LSHIFT);

    let request = RpcRequest::SetKey {
        layer: 2,
        key_index: 41,
        action,
    };
    assert_eq!(
        handle_rpc_request(request, &mut config, &mut state),
        (RpcResponse::Ok, RpcSideEffect::None)
    );
    assert_eq!(config.action_at(2, 41), action);
    assert!(state.status.config_dirty);

    // Only that one key changed.
    let mut expected = DynamicConfig::corne_default();
    expected.layers[2][41] = action;
    assert_eq!(config, expected);
}

#[test]
fn set_key_rejects_invalid_targets_and_actions() {
    let action = Action::key(KeyCode::A);
    let set = |layer, key_index, action| RpcRequest::SetKey {
        layer,
        key_index,
        action,
    };
    assert_rejected(set(8, 0, action), RpcError::InvalidLayer);
    assert_rejected(set(0, 42, action), RpcError::InvalidKeyIndex);
    assert_rejected(set(0, 255, action), RpcError::InvalidKeyIndex);
    assert_rejected(set(0, 0, Action::ToggleLayer(8)), RpcError::InvalidLayer);
    assert_rejected(
        set(0, 0, Action::hold_tap(8, KeyCode::LCTRL, KeyCode::A)),
        RpcError::InvalidProfileId,
    );
    assert_rejected(
        set(0, 0, Action::key(KeyCode(0x1234))),
        RpcError::InvalidParameter,
    );
    assert_rejected(set(0, 0, Action::BtSelect(4)), RpcError::InvalidParameter);
    assert_rejected(
        set(0, 0, Action::BtDisconnect(4)),
        RpcError::InvalidParameter,
    );
}

#[test]
fn set_key_accepts_bt_disconnect_for_every_profile_slot() {
    let (mut config, mut state) = setup();
    for profile in 0..=3u8 {
        let request = RpcRequest::SetKey {
            layer: 1,
            key_index: 36 + profile,
            action: Action::BtDisconnect(profile),
        };
        assert_eq!(
            handle_rpc_request(request, &mut config, &mut state),
            (RpcResponse::Ok, RpcSideEffect::None)
        );
        assert_eq!(
            config.action_at(1, 36 + profile),
            Action::BtDisconnect(profile)
        );
    }
    assert!(state.status.config_dirty);
}

#[test]
fn set_hold_tap_profile_replaces_one_slot() {
    let (mut config, mut state) = setup();
    let profile = HoldTapProfile {
        id: 0,
        flavor: HoldTapFlavor::TapPreferred,
        tapping_term_ms: 200,
        quick_tap_ms: 0,
        require_prior_idle_ms: 0,
        hold_trigger_on_release: false,
        hold_trigger_mask: 0,
    };

    assert_eq!(
        handle_rpc_request(
            RpcRequest::SetHoldTapProfile(profile),
            &mut config,
            &mut state
        ),
        (RpcResponse::Ok, RpcSideEffect::None)
    );
    assert!(state.status.config_dirty);
    assert_eq!(
        handle_rpc_request(
            RpcRequest::GetHoldTapProfile { id: 0 },
            &mut config,
            &mut state
        )
        .0,
        RpcResponse::HoldTapProfile(profile)
    );
    let mut expected = DynamicConfig::corne_default();
    expected.hold_tap_profiles[0] = profile;
    assert_eq!(config, expected);

    assert_rejected(
        RpcRequest::SetHoldTapProfile(HoldTapProfile { id: 8, ..profile }),
        RpcError::InvalidProfileId,
    );
}

#[test]
fn set_combo_replaces_one_slot() {
    let (mut config, mut state) = setup();
    let combo = ComboDef {
        id: 3,
        enabled: true,
        layer_mask: 0b0000_0001,
        timeout_ms: 35,
        keys: ComboKeys::from_slice(&[3, 4]).unwrap(),
        action: Action::key(KeyCode::ESC),
    };

    assert_eq!(
        handle_rpc_request(RpcRequest::SetCombo(combo.clone()), &mut config, &mut state),
        (RpcResponse::Ok, RpcSideEffect::None)
    );
    assert!(state.status.config_dirty);
    assert_eq!(
        handle_rpc_request(RpcRequest::GetCombo { id: 3 }, &mut config, &mut state).0,
        RpcResponse::Combo(combo.clone())
    );
    let mut expected = DynamicConfig::corne_default();
    expected.combos[3] = combo.clone();
    assert_eq!(config, expected);

    assert_rejected(
        RpcRequest::SetCombo(ComboDef {
            id: 16,
            ..combo.clone()
        }),
        RpcError::InvalidComboId,
    );
    assert_rejected(
        RpcRequest::SetCombo(ComboDef {
            keys: ComboKeys::from_slice(&[3]).unwrap(),
            ..combo.clone()
        }),
        RpcError::InvalidParameter,
    );
    assert_rejected(
        RpcRequest::SetCombo(ComboDef {
            keys: ComboKeys::from_slice(&[3, 42]).unwrap(),
            ..combo
        }),
        RpcError::InvalidKeyIndex,
    );
}

#[test]
fn dongle_power_is_apart_from_the_policy_of_the_halves() {
    let (mut config, mut state) = setup();
    let power = DonglePower {
        deep_idle_ms: 5_000,
        ..DonglePower::DEFAULT
    };
    for request in [
        RpcRequest::GetDonglePower,
        RpcRequest::SetDonglePower(power),
    ] {
        assert_eq!(
            handle_rpc_request(request, &mut config, &mut state),
            (
                RpcResponse::Error(RpcError::Unsupported),
                RpcSideEffect::None
            )
        );
    }
    assert!(!state.status.config_dirty);

    state.components.local = Component::Dongle;
    assert_eq!(
        handle_rpc_request(RpcRequest::GetDonglePower, &mut config, &mut state).0,
        RpcResponse::DonglePower(DonglePower::DEFAULT)
    );
    assert_eq!(
        handle_rpc_request(RpcRequest::SetDonglePower(power), &mut config, &mut state),
        (RpcResponse::Ok, RpcSideEffect::ApplyPowerPolicy)
    );
    assert!(state.status.config_dirty);
    assert_eq!(config.dongle_power, power);
    assert_eq!(config.power_policy, PowerPolicy::DEFAULT);

    let invalid = DonglePower {
        deep_idle_subrate: 0,
        ..power
    };
    assert_eq!(
        handle_rpc_request(RpcRequest::SetDonglePower(invalid), &mut config, &mut state).0,
        RpcResponse::Error(RpcError::InvalidParameter)
    );
    assert_eq!(config.dongle_power, power);

    let _ = handle_rpc_request(RpcRequest::ResetDefaults, &mut config, &mut state);
    assert_eq!(config.dongle_power, DonglePower::DEFAULT);
}

#[test]
fn set_power_policy_asks_the_firmware_to_apply_it() {
    let (mut config, mut state) = setup();
    let policy = PowerPolicy {
        short_idle_ms: 2_000,
        deep_idle_ms: 30_000,
        sleep_timeout_ms: 0,
        short_idle_subrate: 8,
        deep_idle_subrate: 32,
        split_tx_power_dbm: -8,
        host_tx_power_dbm: 4,
        battery_report_interval_s: 60,
        debounce_press_ms: 2,
        debounce_release_ms: 15,
    };

    let (response, effect) =
        handle_rpc_request(RpcRequest::SetPowerPolicy(policy), &mut config, &mut state);
    assert_eq!(response, RpcResponse::Ok);
    assert_eq!(effect, RpcSideEffect::ApplyPowerPolicy);
    assert!(effect.applies_power_policy());
    assert!(!effect.persists_config());
    assert!(state.status.config_dirty);
    assert_eq!(config.power_policy, policy);
    assert_eq!(
        handle_rpc_request(RpcRequest::GetPowerPolicy, &mut config, &mut state).0,
        RpcResponse::PowerPolicy(policy)
    );

    let rejected = [
        PowerPolicy {
            host_tx_power_dbm: 1,
            ..policy
        },
        PowerPolicy {
            deep_idle_subrate: 0,
            ..policy
        },
        PowerPolicy {
            short_idle_ms: 30_000,
            ..policy
        },
        PowerPolicy {
            sleep_timeout_ms: 30_000,
            ..policy
        },
        PowerPolicy {
            debounce_release_ms: 101,
            ..policy
        },
        PowerPolicy {
            battery_report_interval_s: 9,
            ..policy
        },
    ];
    for bad in rejected {
        assert_rejected(RpcRequest::SetPowerPolicy(bad), RpcError::InvalidParameter);
    }
}

// ---------------------------------------------------------------------
// Persistence and system requests
// ---------------------------------------------------------------------

#[test]
fn save_config_persists_and_clears_dirty_only_once_stored() {
    let (mut config, mut state) = setup();
    let request = RpcRequest::SetKey {
        layer: 0,
        key_index: 0,
        action: Action::key(KeyCode::CAPS_LOCK),
    };
    let _ = handle_rpc_request(request, &mut config, &mut state);
    let edited = config.clone();

    let (response, effect) = handle_rpc_request(RpcRequest::SaveConfig, &mut config, &mut state);
    assert_eq!(response, RpcResponse::Ok);
    assert_eq!(effect, RpcSideEffect::PersistConfig);
    assert!(effect.persists_config());
    assert!(!effect.applies_power_policy());
    assert_eq!(config, edited, "saving does not change the config");
    assert!(
        state.status.config_dirty,
        "still dirty until the flash write is confirmed"
    );

    // The write failed: report it and stay dirty.
    assert_eq!(
        state.finish_persist(false),
        RpcResponse::Error(RpcError::StorageError)
    );
    assert!(state.status.config_dirty);

    // The retry succeeded.
    assert_eq!(state.finish_persist(true), RpcResponse::Ok);
    assert!(!state.status.config_dirty);

    // Saving a clean config is allowed and persists again.
    assert_eq!(
        handle_rpc_request(RpcRequest::SaveConfig, &mut config, &mut state),
        (RpcResponse::Ok, RpcSideEffect::PersistConfig)
    );
}

#[test]
fn set_display_edits_ram_and_get_display_reports_the_screen_count() {
    let (mut config, mut state) = setup();
    state.screens = 2;
    let mut settings = DisplaySettings {
        screen: 0,
        brightness_pct: 55,
        ..DisplaySettings::default()
    };
    settings.host_names[2] = "Work".try_into().unwrap();

    let (response, effect) = handle_rpc_request(
        RpcRequest::SetDisplay(settings.clone()),
        &mut config,
        &mut state,
    );
    assert_eq!(response, RpcResponse::Ok);
    assert_eq!(effect, RpcSideEffect::None);
    assert!(state.status.config_dirty);
    assert_eq!(
        handle_rpc_request(RpcRequest::GetDisplay, &mut config, &mut state).0,
        RpcResponse::Display {
            screens: 2,
            settings,
        }
    );
}

#[test]
fn set_display_rejects_a_screen_the_firmware_lacks() {
    // Without a screen only screen 0 is accepted, not even the factory
    // screen 1.
    assert_eq!(DisplaySettings::default().screen, 1);
    assert_rejected(
        RpcRequest::SetDisplay(DisplaySettings::default()),
        RpcError::InvalidParameter,
    );
    assert_rejected(
        RpcRequest::SetDisplay(DisplaySettings {
            screen: 0,
            brightness_pct: 0,
            ..DisplaySettings::default()
        }),
        RpcError::InvalidParameter,
    );
    let (mut config, mut state) = setup();
    assert_eq!(
        handle_rpc_request(
            RpcRequest::SetDisplay(DisplaySettings {
                screen: 0,
                ..DisplaySettings::default()
            }),
            &mut config,
            &mut state,
        )
        .0,
        RpcResponse::Ok
    );
    state.screens = 2;
    assert_eq!(
        handle_rpc_request(
            RpcRequest::SetDisplay(DisplaySettings::default()),
            &mut config,
            &mut state,
        )
        .0,
        RpcResponse::Ok
    );
    let (response, _) = handle_rpc_request(
        RpcRequest::SetDisplay(DisplaySettings {
            screen: 2,
            ..DisplaySettings::default()
        }),
        &mut config,
        &mut state,
    );
    assert_eq!(response, RpcResponse::Error(RpcError::InvalidParameter));
}

#[test]
fn reset_defaults_restores_the_factory_config() {
    let (mut config, mut state) = setup();
    config.set_key(1, 5, Action::Bootloader).unwrap();
    config
        .set_power_policy(PowerPolicy {
            sleep_timeout_ms: 0,
            ..PowerPolicy::DEFAULT
        })
        .unwrap();
    assert_ne!(config, DynamicConfig::corne_default());

    let (response, effect) = handle_rpc_request(RpcRequest::ResetDefaults, &mut config, &mut state);
    assert_eq!(response, RpcResponse::Ok);
    assert_eq!(effect, RpcSideEffect::PersistConfigAndApplyPowerPolicy);
    assert!(effect.persists_config());
    assert!(effect.applies_power_policy());
    assert_eq!(config, DynamicConfig::corne_default());
    assert!(
        state.status.config_dirty,
        "flash still holds the old config"
    );

    assert_eq!(state.finish_persist(true), RpcResponse::Ok);
    assert!(!state.status.config_dirty);
}

#[test]
fn set_output_mode_updates_the_status_and_tells_the_firmware() {
    let (mut config, mut state) = setup();
    let config_before = config.clone();

    for mode in [OutputMode::Usb, OutputMode::Ble, OutputMode::Auto] {
        assert_eq!(
            handle_rpc_request(RpcRequest::SetOutputMode(mode), &mut config, &mut state),
            (RpcResponse::Ok, RpcSideEffect::SetOutputMode(mode))
        );
        assert_eq!(state.status.output_mode, mode);
    }
    assert_eq!(config, config_before);
    assert!(!state.status.config_dirty, "the output mode is not config");
}

#[test]
fn enter_bootloader_responds_before_rebooting() {
    let (mut config, mut state) = setup();
    let before = (config.clone(), state);
    assert_eq!(
        handle_rpc_request(
            RpcRequest::EnterBootloader(Component::Left),
            &mut config,
            &mut state
        ),
        (
            RpcResponse::Ok,
            RpcSideEffect::EnterBootloader(Component::Left)
        )
    );
    assert_eq!((config, state), before);
}

#[test]
fn only_connected_components_enter_the_bootloader() {
    use Component::{Dongle, Left, Right};
    let (mut config, mut state) = setup();
    for (local, left, right, reachable) in [
        (Left, true, false, &[Left][..]),
        (Left, true, true, &[Left, Right]),
        (Dongle, false, false, &[Dongle]),
        (Dongle, false, true, &[Dongle, Right]),
        (Dongle, true, true, &[Dongle, Left, Right]),
    ] {
        state.components = Components { local, left, right };
        assert_eq!(
            handle_rpc_request(RpcRequest::GetComponents, &mut config, &mut state),
            (
                RpcResponse::Components(state.components),
                RpcSideEffect::None
            )
        );
        for component in [Dongle, Left, Right] {
            let expected = if reachable.contains(&component) {
                (RpcResponse::Ok, RpcSideEffect::EnterBootloader(component))
            } else {
                (
                    RpcResponse::Error(RpcError::NotConnected),
                    RpcSideEffect::None,
                )
            };
            assert_eq!(
                handle_rpc_request(
                    RpcRequest::EnterBootloader(component),
                    &mut config,
                    &mut state
                ),
                expected
            );
        }
    }
}

#[test]
fn side_effect_helpers_classify_every_variant() {
    use RpcSideEffect as E;
    // (effect, persists config, applies power policy)
    let cases = [
        (E::None, false, false),
        (E::PersistConfig, true, false),
        (E::ApplyPowerPolicy, false, true),
        (E::EnterBootloader(Component::Right), false, false),
        (E::SetOutputMode(OutputMode::Ble), false, false),
        (E::PersistConfigAndApplyPowerPolicy, true, true),
    ];
    for (effect, persists, applies) in cases {
        assert_eq!(effect.persists_config(), persists, "{effect:?}");
        assert_eq!(effect.applies_power_policy(), applies, "{effect:?}");
    }
    assert_eq!(E::default(), E::None);
}

// ---------------------------------------------------------------------
// Wire form
// ---------------------------------------------------------------------

fn encode_request(request: &RpcRequest) -> std::vec::Vec<u8> {
    let mut buf = [0u8; RpcRequest::MAX_ENCODED_LEN];
    encode_rpc_request(request, &mut buf).unwrap().to_vec()
}

#[test]
fn payload_handler_decodes_handles_and_encodes() {
    let (mut config, mut state) = setup();
    let mut response_buf = [0u8; MAX_RPC_PAYLOAD];

    let request = encode_request(&RpcRequest::SetKey {
        layer: 1,
        key_index: 0,
        action: Action::key(KeyCode::ESC),
    });
    let (bytes, effect) = handle_rpc_payload(&request, &mut config, &mut state, &mut response_buf);
    assert_eq!(decode_rpc_response(bytes), Ok(RpcResponse::Ok));
    assert_eq!(effect, RpcSideEffect::None);
    assert_eq!(config.action_at(1, 0), Action::key(KeyCode::ESC));

    let request = encode_request(&RpcRequest::GetLayer { layer: 1 });
    let (bytes, effect) = handle_rpc_payload(&request, &mut config, &mut state, &mut response_buf);
    assert_eq!(effect, RpcSideEffect::None);
    assert_eq!(
        decode_rpc_response(bytes),
        Ok(RpcResponse::Layer {
            layer: 1,
            keys: config.layer_keys(1).unwrap(),
        })
    );

    let request = encode_request(&RpcRequest::SaveConfig);
    let (bytes, effect) = handle_rpc_payload(&request, &mut config, &mut state, &mut response_buf);
    assert_eq!(decode_rpc_response(bytes), Ok(RpcResponse::Ok));
    assert_eq!(effect, RpcSideEffect::PersistConfig);
}

#[test]
fn undecodable_requests_are_answered_with_a_codec_error() {
    let (mut config, mut state) = setup();
    let before = (config.clone(), state);
    let mut response_buf = [0u8; MAX_RPC_PAYLOAD];

    let mut trailing = encode_request(&RpcRequest::Ping(7));
    trailing.push(0);
    let truncated = &encode_request(&RpcRequest::SetPowerPolicy(PowerPolicy::DEFAULT))[..5];
    let garbage: [&[u8]; 5] = [&[], &[0xFF], &[200, 1, 2, 3], &trailing, truncated];
    for request in garbage {
        let (bytes, effect) =
            handle_rpc_payload(request, &mut config, &mut state, &mut response_buf);
        assert_eq!(
            decode_rpc_response(bytes),
            Ok(RpcResponse::Error(RpcError::CodecError)),
            "{request:?}"
        );
        assert_eq!(effect, RpcSideEffect::None);
    }
    assert_eq!((config, state), before);
}

#[test]
fn every_layer_response_of_a_corne_fits_the_rpc_payload() {
    // Worst case: every key is a hold-tap with wide key codes.
    let (mut config, mut state) = setup();
    let widest = Action::HoldTap {
        profile_id: 7,
        hold_code: KeyCode::C_PLAY_PAUSE,
        hold_mods: Modifiers::ALL,
        tap_code: KeyCode::C_VOL_UP,
        tap_mods: Modifiers::ALL,
    };
    for key in 0..42 {
        config.set_key(7, key, widest).unwrap();
    }
    let mut response_buf = [0u8; MAX_RPC_PAYLOAD];
    let request = encode_request(&RpcRequest::GetLayer { layer: 7 });
    let (bytes, _) = handle_rpc_payload(&request, &mut config, &mut state, &mut response_buf);

    assert_eq!(bytes.len(), 3 + 42 * Action::MAX_ENCODED_LEN);
    assert!(matches!(
        decode_rpc_response(bytes),
        Ok(RpcResponse::Layer { layer: 7, keys }) if keys.iter().all(|key| *key == widest)
    ));
}

#[test]
fn response_that_does_not_fit_degrades_to_a_codec_error() {
    let (mut config, mut state) = setup();
    let request = encode_request(&RpcRequest::GetLayer { layer: 0 });

    // Too small for a layer, large enough for an error.
    let mut small = [0u8; 16];
    let (bytes, effect) = handle_rpc_payload(&request, &mut config, &mut state, &mut small);
    assert_eq!(
        decode_rpc_response(bytes),
        Ok(RpcResponse::Error(RpcError::CodecError))
    );
    assert_eq!(effect, RpcSideEffect::None);

    // `Ok` is a single byte, so an edit is acknowledged even in one byte.
    let policy = PowerPolicy {
        debounce_release_ms: 20,
        ..PowerPolicy::DEFAULT
    };
    let request = encode_request(&RpcRequest::SetPowerPolicy(policy));
    let mut tiny = [0u8; 1];
    let (bytes, effect) = handle_rpc_payload(&request, &mut config, &mut state, &mut tiny);
    assert_eq!(decode_rpc_response(bytes), Ok(RpcResponse::Ok));
    assert_eq!(effect, RpcSideEffect::ApplyPowerPolicy);
    assert_eq!(config.power_policy, policy);

    // Nothing fits an empty buffer. The request is still carried out, so
    // its side effect is still due.
    let (bytes, effect) = handle_rpc_payload(&request, &mut config, &mut state, &mut []);
    assert!(bytes.is_empty());
    assert_eq!(effect, RpcSideEffect::ApplyPowerPolicy);
}

#[test]
fn encode_response_or_error_falls_back_step_by_step() {
    let response = RpcResponse::PowerPolicy(PowerPolicy::DEFAULT);

    let mut buf = [0u8; 64];
    assert_eq!(
        decode_rpc_response(encode_response_or_error(&response, &mut buf)),
        Ok(response.clone())
    );

    let mut buf = [0u8; 2];
    assert_eq!(
        decode_rpc_response(encode_response_or_error(&response, &mut buf)),
        Ok(RpcResponse::Error(RpcError::CodecError))
    );

    let mut buf = [0u8; 1];
    assert!(encode_response_or_error(&response, &mut buf).is_empty());

    // The persist outcome is encoded the same way.
    let mut state = RpcRuntimeState::new(0, 1, 0, false);
    let mut buf = [0u8; 8];
    assert_eq!(
        decode_rpc_response(encode_response_or_error(
            &state.finish_persist(false),
            &mut buf
        )),
        Ok(RpcResponse::Error(RpcError::StorageError))
    );
}
