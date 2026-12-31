//! Golden byte vectors pinning the `postcard` wire format of every message.
//!
//! The expected bytes were derived from `docs/protocol.md` with an independent
//! encoder, not copied from this crate's output, and `web/src/protocol` must
//! produce the same bytes. A failure here means the wire format changed: bump
//! `PROTOCOL_VERSION` and update the doc and the TypeScript codec together.
//!
//! Run `cargo test -p wren-protocol --test golden -- --nocapture` to print the
//! vectors.

use core::fmt::Debug;

use serde::Serialize;
use serde::de::DeserializeOwned;
use wren_protocol::codec::{self, CodecError};
use wren_protocol::{
    Action, ComboDef, ComboKeys, Component, Components, DeviceInfo, DisplaySettings, DonglePower,
    HOST_NAME_LEN, HoldTapFlavor, HoldTapProfile, KeyCode, LAYER_NAME_LEN, LayerKeys, LiveStatus,
    MAX_BT_PROFILES, MAX_KEYS, MAX_RPC_PAYLOAD, Modifiers, OutputMode, PROTOCOL_VERSION,
    PowerPolicy, PowerState, RpcError, RpcRequest, RpcResponse, SplitCentralCommand,
    SplitPeripheralEvent, decode_rpc_request, decode_rpc_response, decode_split_command,
    decode_split_event, encode_rpc_request, encode_rpc_response, encode_split_command,
    encode_split_event,
};
use wren_protocol::{
    BlePhy, DirectedOutcome, HostLinkDiag, LinkDiagnostics, ParamTuneState, ReconnectDiagnostics,
    ReconnectPath, SplitLinkDiag,
};

/// Parses `"00 2a"` into bytes.
fn hex(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).expect("golden vectors are hex bytes"))
        .collect()
}

fn to_hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Asserts that `value` encodes to exactly `golden` and that `golden` decodes
/// back to `value`.
#[track_caller]
fn assert_golden<T>(name: &str, value: &T, golden: &str)
where
    T: Serialize + DeserializeOwned + PartialEq + Debug,
{
    let mut buf = [0u8; MAX_RPC_PAYLOAD];
    let encoded = codec::encode(value, &mut buf).expect("golden message fits in MAX_RPC_PAYLOAD");
    println!("{name:<44} {}", to_hex(encoded));
    assert_eq!(to_hex(encoded), golden, "encoding of {name}");
    let decoded: T = codec::decode(&hex(golden)).expect("golden vector decodes");
    assert_eq!(&decoded, value, "decoding of {name}");
}

/// Corne right-half key positions: columns 6..12 of rows 0..3, plus all six
/// thumb keys (36..42).
const RIGHT_HAND_MASK: u64 = 0x3ff_c0fc_0fc0;

fn home_row_mod_profile() -> HoldTapProfile {
    HoldTapProfile {
        id: 0,
        flavor: HoldTapFlavor::Balanced,
        tapping_term_ms: 280,
        quick_tap_ms: 175,
        require_prior_idle_ms: 150,
        hold_trigger_on_release: true,
        hold_trigger_mask: RIGHT_HAND_MASK,
    }
}

fn escape_combo() -> ComboDef {
    ComboDef {
        id: 3,
        enabled: true,
        layer_mask: ComboDef::ALL_LAYERS,
        timeout_ms: 50,
        keys: ComboKeys::from_slice(&[0, 1]).unwrap(),
        action: Action::key(KeyCode::ESC),
    }
}

fn corne_device_info() -> DeviceInfo {
    DeviceInfo {
        protocol_version: PROTOCOL_VERSION,
        firmware_major: 0,
        firmware_minor: 1,
        firmware_patch: 0,
        key_count: 42,
        layer_count: 8,
        hold_tap_profile_count: 8,
        combo_count: 16,
        has_rc_clock: false,
    }
}

fn idle_ble_status() -> LiveStatus {
    LiveStatus {
        power_state: PowerState::ShortIdle,
        output_mode: OutputMode::Ble,
        usb_connected: false,
        ble_connected: true,
        active_bt_profile: 1,
        split_connected: true,
        active_layer_mask: 0b0000_0011,
        central_battery_pct: 87,
        peripheral_battery_pct: wren_protocol::BATTERY_UNKNOWN,
        split_subrate_factor: 4,
        config_dirty: true,
    }
}

/// One of every `Action` variant, in discriminant order.
fn every_action() -> [Action; 14] {
    [
        Action::NoOp,
        Action::Transparent,
        Action::key(KeyCode::A),
        Action::MomentaryLayer(1),
        Action::ToggleLayer(2),
        Action::hold_tap(1, KeyCode::RGUI, KeyCode::SEMI),
        Action::layer_tap(0, 2, KeyCode::SPACE),
        Action::BtSelect(3),
        Action::BtClear,
        Action::OutputToggle,
        Action::Bootloader,
        Action::SleepNow,
        Action::BtDisconnect(2),
        Action::BootloaderOn(Component::Right),
    ]
}

#[test]
fn rpc_request_ping() {
    assert_golden("RpcRequest::Ping(42)", &RpcRequest::Ping(42), "00 2a");
    assert_golden(
        "RpcRequest::Ping(u32::MAX)",
        &RpcRequest::Ping(u32::MAX),
        "00 ff ff ff ff 0f",
    );
}

#[test]
fn rpc_request_set_key() {
    assert_golden(
        "RpcRequest::SetKey (LS(A))",
        &RpcRequest::SetKey {
            layer: 1,
            key_index: 13,
            action: Action::key_with_mods(KeyCode::A, Modifiers::LSHIFT),
        },
        "04 01 0d 02 04 02",
    );
    assert_golden(
        "RpcRequest::SetKey (HoldTap LCTRL/A)",
        &RpcRequest::SetKey {
            layer: 0,
            key_index: 13,
            action: Action::hold_tap(0, KeyCode::LCTRL, KeyCode::A),
        },
        "04 00 0d 05 00 e0 01 00 04 00",
    );
    assert_golden(
        "RpcRequest::SetKey (consumer C_VOL_UP)",
        &RpcRequest::SetKey {
            layer: 2,
            key_index: 41,
            action: Action::key(KeyCode::C_VOL_UP),
        },
        "04 02 29 02 e9 81 02 00",
    );
}

#[test]
fn rpc_request_set_hold_tap_profile() {
    assert_golden(
        "RpcRequest::SetHoldTapProfile",
        &RpcRequest::SetHoldTapProfile(home_row_mod_profile()),
        "06 00 01 98 02 af 01 96 01 01 c0 9f f0 87 fc 7f",
    );
    assert_golden(
        "RpcRequest::SetHoldTapProfile (max values)",
        &RpcRequest::SetHoldTapProfile(HoldTapProfile {
            id: 7,
            flavor: HoldTapFlavor::TapPreferred,
            tapping_term_ms: u16::MAX,
            quick_tap_ms: 0,
            require_prior_idle_ms: 0,
            hold_trigger_on_release: false,
            hold_trigger_mask: u64::MAX,
        }),
        "06 07 02 ff ff 03 00 00 00 ff ff ff ff ff ff ff ff ff 01",
    );
}

#[test]
fn rpc_request_set_power_policy() {
    assert_golden(
        "RpcRequest::SetPowerPolicy(default)",
        &RpcRequest::SetPowerPolicy(PowerPolicy::default()),
        "0a e0 d4 03 e0 a7 12 80 ba b7 03 04 10 fc 00 ac 02 01 0a",
    );
    assert_golden(
        "RpcRequest::SetPowerPolicy(custom)",
        &RpcRequest::SetPowerPolicy(PowerPolicy {
            short_idle_ms: 1_000,
            deep_idle_ms: 30_000,
            sleep_timeout_ms: 0,
            short_idle_subrate: 2,
            deep_idle_subrate: 32,
            split_tx_power_dbm: -20,
            host_tx_power_dbm: 8,
            battery_report_interval_s: 60,
            debounce_press_ms: 5,
            debounce_release_ms: 5,
        }),
        "0a e8 07 b0 ea 01 00 02 20 ec 08 3c 05 05",
    );
}

#[test]
fn rpc_request_remaining_variants() {
    assert_golden(
        "RpcRequest::GetDeviceInfo",
        &RpcRequest::GetDeviceInfo,
        "01",
    );
    assert_golden(
        "RpcRequest::GetStatusWithBattery",
        &RpcRequest::GetStatusWithBattery,
        "11",
    );
    assert_golden(
        "RpcRequest::GetComponents",
        &RpcRequest::GetComponents,
        "12",
    );
    assert_golden("RpcRequest::GetStatus", &RpcRequest::GetStatus, "02");
    assert_golden(
        "RpcRequest::GetLayer",
        &RpcRequest::GetLayer { layer: 2 },
        "03 02",
    );
    assert_golden(
        "RpcRequest::GetHoldTapProfile",
        &RpcRequest::GetHoldTapProfile { id: 1 },
        "05 01",
    );
    assert_golden(
        "RpcRequest::GetCombo",
        &RpcRequest::GetCombo { id: 3 },
        "07 03",
    );
    assert_golden(
        "RpcRequest::SetCombo",
        &RpcRequest::SetCombo(escape_combo()),
        "08 03 01 ff 32 02 00 01 02 29 00",
    );
    assert_golden(
        "RpcRequest::GetPowerPolicy",
        &RpcRequest::GetPowerPolicy,
        "09",
    );
    assert_golden("RpcRequest::SaveConfig", &RpcRequest::SaveConfig, "0b");
    assert_golden(
        "RpcRequest::ResetDefaults",
        &RpcRequest::ResetDefaults,
        "0c",
    );
    assert_golden(
        "RpcRequest::SetOutputMode(Ble)",
        &RpcRequest::SetOutputMode(OutputMode::Ble),
        "0d 02",
    );
    assert_golden(
        "RpcRequest::EnterBootloader(Right)",
        &RpcRequest::EnterBootloader(Component::Right),
        "0e 02",
    );
}

#[test]
fn dongle_power() {
    assert_golden(
        "RpcRequest::GetDonglePower",
        &RpcRequest::GetDonglePower,
        "15",
    );
    assert_golden(
        "RpcRequest::SetDonglePower(default)",
        &RpcRequest::SetDonglePower(DonglePower::DEFAULT),
        "16 00 00 00 04 10",
    );
    assert_golden(
        "RpcResponse::DonglePower",
        &RpcResponse::DonglePower(DonglePower {
            short_idle_ms: 2_000,
            deep_idle_ms: 15_000,
            sleep_timeout_ms: 3_600_000,
            ..DonglePower::DEFAULT
        }),
        "0e d0 0f 98 75 80 dd db 01 04 10",
    );
}

#[test]
fn display_settings() {
    assert_golden("RpcRequest::GetDisplay", &RpcRequest::GetDisplay, "13");
    assert_golden(
        "RpcRequest::SetDisplay(default)",
        &RpcRequest::SetDisplay(DisplaySettings::default()),
        "14 01 64 00 00 04 44 45 53 4b 03 4d 41 43 00 00 04 42 61 73 65 03 4e 61 76 03 4e 75 6d 03 53 79 73 00 00 00 00",
    );
    // The same settings and bytes as the configurator's vectors.ts.
    let mut settings = DisplaySettings {
        screen: 1,
        brightness_pct: 80,
        off_after_min: 255,
        host_names: Default::default(),
        layer_names: Default::default(),
    };
    for (slot, name) in settings
        .host_names
        .iter_mut()
        .zip(["USB", "A ~", "", "", "B"])
    {
        slot.push_str(name).unwrap();
    }
    settings.layer_names[0].push_str("Base").unwrap();
    settings.layer_names[7].push_str("Z").unwrap();
    assert_golden(
        "RpcResponse::Display",
        &RpcResponse::Display {
            screens: 2,
            settings,
        },
        "0d 02 01 50 ff 03 55 53 42 03 41 20 7e 00 00 01 42 04 42 61 73 65 00 00 00 00 00 00 01 5a",
    );
    // An 11-byte host name does not fit its 10 bytes.
    let mut too_long = hex("14 00 50 0a 0b");
    too_long.extend([b'a'; 11]);
    too_long.extend(hex("00 00 00 00 00 00 00 00 00 00 00 00"));
    assert!(decode_rpc_request(&too_long).is_err());
}

#[test]
fn rpc_response_device_info() {
    assert_golden(
        "RpcResponse::DeviceInfo",
        &RpcResponse::DeviceInfo(corne_device_info()),
        "02 01 00 01 00 2a 08 08 10 00",
    );
}

#[test]
fn diagnostics_golden() {
    assert_golden(
        "RpcRequest::GetDiagnostics",
        &RpcRequest::GetDiagnostics,
        "0f",
    );
    let mut hosts = [HostLinkDiag::default(); 4];
    hosts[0] = HostLinkDiag {
        connected: true,
        conn_interval_us: 15_000,
        peripheral_latency: 30,
        supervision_timeout_ms: 4_000,
        tx_phy: BlePhy::Le2M,
        rx_phy: BlePhy::Le1M,
        att_mtu: 247,
        tune_state: ParamTuneState::Optimal,
        tune_rung: 1,
    };
    let diag = LinkDiagnostics {
        active_slot: 1,
        hosts,
        split: SplitLinkDiag {
            connected: true,
            conn_interval_us: 7_500,
            peripheral_latency: 0,
            supervision_timeout_ms: 500,
            subrate_factor: 16,
            subrate_continuation: 3,
            tx_phy: BlePhy::Le1M,
            rx_phy: BlePhy::Le2M,
            att_mtu: 23,
            subrate_retries: 2,
            seq_gaps: 1,
        },
        hid_queue_peak: 7,
        hid_queue_drops: 0,
        hid_reports_sent: 300,
        ble_notify_errors: 1,
        max_notify_us: 650,
        split_events_rx: 257,
        split_batches_rx: 32,
        active_ms: 1000,
        short_idle_ms: 2000,
        deep_idle_ms: 15000,
        matrix_wakes: 5,
    };
    assert_golden(
        "RpcResponse::Diagnostics",
        &RpcResponse::Diagnostics(diag),
        "09 01 01 98 75 1e a0 1f 02 01 f7 01 02 01 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 01 cc 3a 00 f4 03 10 03 01 02 17 02 01 07 00 ac 02 01 8a 05 81 02 20 e8 07 d0 0f 98 75 05",
    );
}

#[test]
fn diagnostics_maxima_fit_minimum_att_mtu() {
    let host = HostLinkDiag {
        connected: true,
        conn_interval_us: u32::MAX,
        peripheral_latency: u16::MAX,
        supervision_timeout_ms: u16::MAX,
        tx_phy: BlePhy::LeCoded,
        rx_phy: BlePhy::LeCoded,
        att_mtu: u16::MAX,
        tune_state: ParamTuneState::HostSlowOverride,
        tune_rung: 3,
    };
    let diag = LinkDiagnostics {
        active_slot: 3,
        hosts: [host; 4],
        split: SplitLinkDiag {
            connected: true,
            conn_interval_us: u32::MAX,
            peripheral_latency: u16::MAX,
            supervision_timeout_ms: u16::MAX,
            subrate_factor: u16::MAX,
            subrate_continuation: u16::MAX,
            tx_phy: BlePhy::LeCoded,
            rx_phy: BlePhy::LeCoded,
            att_mtu: u16::MAX,
            subrate_retries: u16::MAX,
            seq_gaps: u16::MAX,
        },
        hid_queue_peak: u16::MAX,
        hid_queue_drops: u16::MAX,
        hid_reports_sent: u32::MAX,
        ble_notify_errors: u16::MAX,
        max_notify_us: u32::MAX,
        split_events_rx: u32::MAX,
        split_batches_rx: u32::MAX,
        active_ms: u32::MAX,
        short_idle_ms: u32::MAX,
        deep_idle_ms: u32::MAX,
        matrix_wakes: u32::MAX,
    };
    let mut buf = [0; MAX_RPC_PAYLOAD];
    let encoded = encode_rpc_response(&RpcResponse::Diagnostics(diag), &mut buf).unwrap();
    assert_eq!(encoded.len(), 156);
    assert!(encoded.len().div_ceil(23 - 3 - 4) <= 16);
}

#[test]
fn reconnect_diagnostics_golden() {
    assert_golden(
        "RpcRequest::GetReconnectDiagnostics",
        &RpcRequest::GetReconnectDiagnostics,
        "10",
    );
    assert_golden(
        "RpcResponse::ReconnectDiagnostics (fresh boot)",
        &RpcResponse::ReconnectDiagnostics(ReconnectDiagnostics::default()),
        "0a 00 00 00 00 00 00 00 00",
    );
    let diag = ReconnectDiagnostics {
        woke_from_off: true,
        burst: true,
        directed: DirectedOutcome::TimedOut,
        adv_start_ms: 12,
        connect_ms: 300,
        trusted_ms: 70_000,
        path: ReconnectPath::Undirected,
        slot: 2,
    };
    assert_golden(
        "RpcResponse::ReconnectDiagnostics",
        &RpcResponse::ReconnectDiagnostics(diag),
        "0a 01 01 02 0c ac 02 f0 a2 04 01 02",
    );
    let max = ReconnectDiagnostics {
        directed: DirectedOutcome::Cancelled,
        adv_start_ms: u32::MAX,
        connect_ms: u32::MAX,
        trusted_ms: u32::MAX,
        path: ReconnectPath::Directed,
        slot: u8::MAX,
        ..diag
    };
    let mut buf = [0; MAX_RPC_PAYLOAD];
    let encoded = encode_rpc_response(&RpcResponse::ReconnectDiagnostics(max), &mut buf).unwrap();
    assert_eq!(encoded.len(), 21);
}

#[test]
fn rpc_response_status() {
    assert_golden(
        "RpcResponse::Status",
        &RpcResponse::Status(idle_ble_status()),
        "03 01 02 00 01 01 01 03 57 ff 04 01",
    );
    assert_golden(
        "RpcResponse::StatusWithBattery",
        &RpcResponse::StatusWithBattery {
            status: idle_ble_status(),
            central_battery_mv: 4021,
            peripheral_battery_mv: 4187,
        },
        "0b 01 02 00 01 01 01 03 57 ff 04 01 b5 1f db 20",
    );
    assert_golden(
        "RpcResponse::Components",
        &RpcResponse::Components(Components {
            local: Component::Dongle,
            left: false,
            right: true,
        }),
        "0c 00 00 01",
    );
}

/// The discriminants that existed before `BtDisconnect` was appended. Configs
/// stored in flash depend on these never changing.
#[test]
fn action_discriminants_0_to_11_are_unchanged() {
    assert_golden("Action::NoOp", &Action::NoOp, "00");
    assert_golden("Action::Transparent", &Action::Transparent, "01");
    assert_golden(
        "Action::Key (LS(N9))",
        &Action::key_with_mods(KeyCode::N9, Modifiers::LSHIFT),
        "02 26 02",
    );
    assert_golden(
        "Action::MomentaryLayer(1)",
        &Action::MomentaryLayer(1),
        "03 01",
    );
    assert_golden("Action::ToggleLayer(2)", &Action::ToggleLayer(2), "04 02");
    assert_golden(
        "Action::HoldTap",
        &Action::hold_tap(1, KeyCode::RGUI, KeyCode::SEMI),
        "05 01 e7 01 00 33 00",
    );
    assert_golden(
        "Action::LayerTap",
        &Action::layer_tap(0, 2, KeyCode::SPACE),
        "06 00 02 2c 00",
    );
    assert_golden("Action::BtSelect(3)", &Action::BtSelect(3), "07 03");
    assert_golden("Action::BtClear", &Action::BtClear, "08");
    assert_golden("Action::OutputToggle", &Action::OutputToggle, "09");
    assert_golden("Action::Bootloader", &Action::Bootloader, "0a");
    assert_golden("Action::SleepNow", &Action::SleepNow, "0b");
}

#[test]
fn action_bt_disconnect_is_discriminant_12() {
    assert_golden("Action::BtDisconnect(0)", &Action::BtDisconnect(0), "0c 00");
    assert_golden("Action::BtDisconnect(1)", &Action::BtDisconnect(1), "0c 01");
    assert_golden("Action::BtDisconnect(2)", &Action::BtDisconnect(2), "0c 02");
    assert_golden("Action::BtDisconnect(3)", &Action::BtDisconnect(3), "0c 03");

    // The exact wire bytes are [12, n] for every profile slot.
    let mut buf = [0u8; Action::MAX_ENCODED_LEN];
    for slot in 0..MAX_BT_PROFILES as u8 {
        let action = Action::BtDisconnect(slot);
        let encoded = codec::encode(&action, &mut buf).unwrap();
        assert_eq!(encoded, [12, slot]);
        assert_eq!(codec::decode::<Action>(&[12, slot]), Ok(action));
    }

    // Carried inside the RPC that assigns it to a key.
    assert_golden(
        "RpcRequest::SetKey (BtDisconnect(3))",
        &RpcRequest::SetKey {
            layer: 2,
            key_index: 5,
            action: Action::BtDisconnect(3),
        },
        "04 02 05 0c 03",
    );

    // The slot byte is required.
    assert_eq!(
        codec::decode::<Action>(&[12]),
        Err(CodecError::UnexpectedEnd)
    );
}

#[test]
fn action_bootloader_on_is_discriminant_13() {
    assert_golden(
        "Action::BootloaderOn(Dongle)",
        &Action::BootloaderOn(Component::Dongle),
        "0d 00",
    );
    assert_golden(
        "Action::BootloaderOn(Left)",
        &Action::BootloaderOn(Component::Left),
        "0d 01",
    );
    assert_golden(
        "Action::BootloaderOn(Right)",
        &Action::BootloaderOn(Component::Right),
        "0d 02",
    );

    // The board is required and must be one of the three, and 14 is still
    // not an Action.
    assert_eq!(
        codec::decode::<Action>(&[13]),
        Err(CodecError::UnexpectedEnd)
    );
    assert_eq!(
        codec::decode::<Action>(&[13, 3]),
        Err(CodecError::Malformed)
    );
    assert_eq!(codec::decode::<Action>(&[14]), Err(CodecError::Malformed));
}

#[test]
fn rpc_response_layer_covers_every_action_variant() {
    assert_golden(
        "RpcResponse::Layer (every Action variant)",
        &RpcResponse::Layer {
            layer: 1,
            keys: LayerKeys::from_slice(&every_action()).unwrap(),
        },
        "04 01 0e 00 01 02 04 00 03 01 04 02 05 01 e7 01 00 33 00 06 00 02 2c 00 07 03 08 09 0a 0b 0c 02 0d 02",
    );
}

#[test]
fn rpc_response_remaining_variants() {
    assert_golden("RpcResponse::Pong(42)", &RpcResponse::Pong(42), "00 2a");
    assert_golden("RpcResponse::Ok", &RpcResponse::Ok, "01");
    assert_golden(
        "RpcResponse::HoldTapProfile",
        &RpcResponse::HoldTapProfile(home_row_mod_profile()),
        "05 00 01 98 02 af 01 96 01 01 c0 9f f0 87 fc 7f",
    );
    assert_golden(
        "RpcResponse::Combo",
        &RpcResponse::Combo(escape_combo()),
        "06 03 01 ff 32 02 00 01 02 29 00",
    );
    assert_golden(
        "RpcResponse::PowerPolicy(default)",
        &RpcResponse::PowerPolicy(PowerPolicy::default()),
        "07 e0 d4 03 e0 a7 12 80 ba b7 03 04 10 fc 00 ac 02 01 0a",
    );
}

#[test]
fn rpc_error_discriminants() {
    let errors = [
        (RpcError::InvalidLayer, "08 00"),
        (RpcError::InvalidKeyIndex, "08 01"),
        (RpcError::InvalidProfileId, "08 02"),
        (RpcError::InvalidComboId, "08 03"),
        (RpcError::InvalidParameter, "08 04"),
        (RpcError::StorageError, "08 05"),
        (RpcError::CodecError, "08 06"),
        (RpcError::Unsupported, "08 07"),
        (RpcError::NotConnected, "08 08"),
    ];
    for (error, golden) in errors {
        assert_golden(
            &format!("RpcResponse::Error({error:?})"),
            &RpcResponse::Error(error),
            golden,
        );
    }
}

#[test]
fn enum_discriminants() {
    assert_golden(
        "HoldTapFlavor::HoldPreferred",
        &HoldTapFlavor::HoldPreferred,
        "00",
    );
    assert_golden("HoldTapFlavor::Balanced", &HoldTapFlavor::Balanced, "01");
    assert_golden(
        "HoldTapFlavor::TapPreferred",
        &HoldTapFlavor::TapPreferred,
        "02",
    );
    assert_golden("PowerState::Active", &PowerState::Active, "00");
    assert_golden("PowerState::ShortIdle", &PowerState::ShortIdle, "01");
    assert_golden("PowerState::DeepIdle", &PowerState::DeepIdle, "02");
    assert_golden(
        "PowerState::CoordinatedSleep",
        &PowerState::CoordinatedSleep,
        "03",
    );
    assert_golden("OutputMode::Auto", &OutputMode::Auto, "00");
    assert_golden("OutputMode::Usb", &OutputMode::Usb, "01");
    assert_golden("OutputMode::Ble", &OutputMode::Ble, "02");
}

#[test]
fn key_code_and_modifiers_are_bare_integers() {
    assert_golden("KeyCode::A", &KeyCode::A, "04");
    assert_golden("KeyCode(0x7f)", &KeyCode(0x7F), "7f");
    assert_golden("KeyCode::VOLUME_UP", &KeyCode::VOLUME_UP, "80 01");
    assert_golden("KeyCode::RGUI", &KeyCode::RGUI, "e7 01");
    assert_golden("KeyCode::C_PLAY_PAUSE", &KeyCode::C_PLAY_PAUSE, "cd 81 02");
    assert_golden("KeyCode::C_MUTE", &KeyCode::C_MUTE, "e2 81 02");
    assert_golden("KeyCode::C_VOL_DN", &KeyCode::C_VOL_DN, "ea 81 02");
    assert_golden("KeyCode(0xffff)", &KeyCode(0xFFFF), "ff ff 03");
    assert_golden("Modifiers::NONE", &Modifiers::NONE, "00");
    assert_golden("Modifiers::RGUI", &Modifiers::RGUI, "80");
    assert_golden("Modifiers::ALL", &Modifiers::ALL, "ff");
}

#[test]
fn split_peripheral_event() {
    assert_golden(
        "SplitPeripheralEvent::KeyBatch",
        &SplitPeripheralEvent::KeyBatch {
            seq: 255,
            pressed_mask: 0x00FF_FFFF,
            edges: (0..8)
                .map(|row| wren_protocol::SplitKeyEdge::new(row, 7 - row, row % 2 == 0))
                .collect(),
        },
        "04 ff ff ff ff 07 08 b8 31 aa 23 9c 15 8e 07",
    );
    assert_golden(
        "SplitPeripheralEvent::KeyBatch (empty confirmation)",
        &SplitPeripheralEvent::KeyBatch {
            seq: 0,
            pressed_mask: 0,
            edges: heapless::Vec::new(),
        },
        "04 00 00 00",
    );
    assert_golden(
        "SplitPeripheralEvent::KeyBatch (longest)",
        &SplitPeripheralEvent::KeyBatch {
            seq: 7,
            pressed_mask: u32::MAX,
            edges: (0..8)
                .map(|row| wren_protocol::SplitKeyEdge::new(row, 7 - row, row % 2 == 0))
                .collect(),
        },
        "04 07 ff ff ff ff 0f 08 b8 31 aa 23 9c 15 8e 07",
    );
    assert_golden(
        "SplitPeripheralEvent::KeyEvent",
        &SplitPeripheralEvent::KeyEvent {
            row: 2,
            col: 5,
            pressed: true,
        },
        "00 02 05 01",
    );
    assert_golden(
        "SplitPeripheralEvent::BatteryLevel",
        &SplitPeripheralEvent::BatteryLevel {
            percent: 87,
            millivolts: 3950,
        },
        "01 57 ee 1e",
    );
    assert_golden(
        "SplitPeripheralEvent::SleepAck",
        &SplitPeripheralEvent::SleepAck,
        "02",
    );
    assert_golden(
        "SplitPeripheralEvent::Pong(0xbeef)",
        &SplitPeripheralEvent::Pong(0xBEEF),
        "03 ef fd 02",
    );
}

#[test]
fn split_central_command() {
    assert_golden(
        "SplitCentralCommand::EnterBootloader",
        &SplitCentralCommand::EnterBootloader,
        "05",
    );
    assert_golden(
        "SplitCentralCommand::EnterSleep",
        &SplitCentralCommand::EnterSleep,
        "00",
    );
    assert_golden(
        "SplitCentralCommand::SetTxPower(-4)",
        &SplitCentralCommand::SetTxPower(-4),
        "01 fc",
    );
    assert_golden(
        "SplitCentralCommand::SetDebounce",
        &SplitCentralCommand::SetDebounce {
            press_ms: 1,
            release_ms: 10,
        },
        "02 01 0a",
    );
    assert_golden(
        "SplitCentralCommand::SetBatteryInterval(300)",
        &SplitCentralCommand::SetBatteryInterval(300),
        "03 ac 02",
    );
    assert_golden(
        "SplitCentralCommand::Ping(0xbeef)",
        &SplitCentralCommand::Ping(0xBEEF),
        "04 ef fd 02",
    );
}

#[test]
fn typed_helpers_round_trip() {
    let mut buf = [0u8; MAX_RPC_PAYLOAD];

    let request = RpcRequest::SetCombo(escape_combo());
    let bytes = encode_rpc_request(&request, &mut buf).unwrap();
    assert_eq!(bytes, hex("08 03 01 ff 32 02 00 01 02 29 00"));
    assert_eq!(decode_rpc_request(bytes), Ok(request));

    let response = RpcResponse::Status(idle_ble_status());
    let bytes = encode_rpc_response(&response, &mut buf).unwrap();
    assert_eq!(bytes, hex("03 01 02 00 01 01 01 03 57 ff 04 01"));
    assert_eq!(decode_rpc_response(bytes), Ok(response));

    let event = SplitPeripheralEvent::KeyEvent {
        row: 2,
        col: 5,
        pressed: true,
    };
    let mut small = [0u8; SplitPeripheralEvent::MAX_ENCODED_LEN];
    let bytes = encode_split_event(&event, &mut small).unwrap();
    assert_eq!(bytes, hex("00 02 05 01"));
    assert_eq!(decode_split_event(bytes), Ok(event));

    let command = SplitCentralCommand::EnterSleep;
    let mut small = [0u8; SplitCentralCommand::MAX_ENCODED_LEN];
    let bytes = encode_split_command(&command, &mut small).unwrap();
    assert_eq!(bytes, hex("00"));
    assert_eq!(decode_split_command(bytes), Ok(command));
}

#[test]
fn encode_reports_a_full_buffer() {
    let mut buf = [0u8; 5];
    assert_eq!(
        encode_rpc_request(&RpcRequest::Ping(u32::MAX), &mut buf),
        Err(CodecError::BufferTooSmall)
    );
    let mut empty = [0u8; 0];
    assert_eq!(
        encode_split_command(&SplitCentralCommand::EnterSleep, &mut empty),
        Err(CodecError::BufferTooSmall)
    );
}

#[test]
fn decode_rejects_truncated_input() {
    assert_eq!(decode_rpc_request(&[]), Err(CodecError::UnexpectedEnd));
    assert_eq!(
        decode_rpc_request(&hex("00")),
        Err(CodecError::UnexpectedEnd)
    );
    assert_eq!(
        decode_rpc_request(&hex("04 01 0d 02 04")),
        Err(CodecError::UnexpectedEnd)
    );
    assert_eq!(
        decode_rpc_response(&hex("02 01 00 01 00 2a 08 08 10")),
        Err(CodecError::UnexpectedEnd)
    );
    assert_eq!(
        decode_split_event(&hex("00 02 05")),
        Err(CodecError::UnexpectedEnd)
    );
    assert_eq!(
        decode_split_command(&hex("01")),
        Err(CodecError::UnexpectedEnd)
    );
}

#[test]
fn decode_rejects_trailing_bytes() {
    assert_eq!(
        decode_rpc_request(&hex("00 2a 00")),
        Err(CodecError::TrailingBytes)
    );
    assert_eq!(
        decode_rpc_response(&hex("01 00")),
        Err(CodecError::TrailingBytes)
    );
    assert_eq!(
        decode_split_event(&hex("02 00")),
        Err(CodecError::TrailingBytes)
    );
    assert_eq!(
        decode_split_command(&hex("00 00")),
        Err(CodecError::TrailingBytes)
    );
}

#[test]
fn decode_rejects_malformed_input() {
    // Discriminants one past the last variant of each enum.
    assert_eq!(decode_rpc_request(&hex("17")), Err(CodecError::Malformed));
    assert_eq!(decode_rpc_response(&hex("0f")), Err(CodecError::Malformed));
    // ReconnectDiagnostics with DirectedOutcome 5 and ReconnectPath 3.
    assert_eq!(
        decode_rpc_response(&hex("0a 00 00 05 00 00 00 00 00")),
        Err(CodecError::Malformed)
    );
    assert_eq!(
        decode_rpc_response(&hex("0a 00 00 00 00 00 00 03 00")),
        Err(CodecError::Malformed)
    );
    assert_eq!(
        decode_rpc_response(&hex("08 09")),
        Err(CodecError::Malformed)
    );
    assert_eq!(decode_split_event(&hex("05")), Err(CodecError::Malformed));
    assert_eq!(
        decode_split_event(&hex("04 00 00 09 00 00 00 00 00 00 00 00 00")),
        Err(CodecError::Malformed)
    );
    assert_eq!(decode_split_command(&hex("06")), Err(CodecError::Malformed));
    // SetKey with Action discriminant 14.
    assert_eq!(
        decode_rpc_request(&hex("04 00 00 0e")),
        Err(CodecError::Malformed)
    );
    // SetOutputMode with OutputMode discriminant 3.
    assert_eq!(
        decode_rpc_request(&hex("0d 03")),
        Err(CodecError::Malformed)
    );
    // EnterBootloader with Component discriminant 3.
    assert_eq!(
        decode_rpc_request(&hex("0e 03")),
        Err(CodecError::Malformed)
    );
    // KeyEvent with `pressed` = 2.
    assert_eq!(
        decode_split_event(&hex("00 02 05 02")),
        Err(CodecError::Malformed)
    );
    // Ping whose u32 varint overflows 32 bits.
    assert_eq!(
        decode_rpc_request(&hex("00 ff ff ff ff 1f")),
        Err(CodecError::Malformed)
    );
    // SetCombo listing 5 keys; the limit is 4.
    assert_eq!(
        decode_rpc_request(&hex("08 03 01 ff 32 05 00 01 02 03 04 00")),
        Err(CodecError::Malformed)
    );
}

#[test]
fn every_request_fits_its_documented_bound() {
    let mut buf = [0u8; MAX_RPC_PAYLOAD];
    let worst_action = Action::HoldTap {
        profile_id: u8::MAX,
        hold_code: KeyCode(u16::MAX),
        hold_mods: Modifiers::ALL,
        tap_code: KeyCode(u16::MAX),
        tap_mods: Modifiers::ALL,
    };
    let worst_requests = [
        RpcRequest::Ping(u32::MAX),
        RpcRequest::SetKey {
            layer: u8::MAX,
            key_index: u8::MAX,
            action: worst_action,
        },
        RpcRequest::SetHoldTapProfile(HoldTapProfile {
            id: u8::MAX,
            flavor: HoldTapFlavor::TapPreferred,
            tapping_term_ms: u16::MAX,
            quick_tap_ms: u16::MAX,
            require_prior_idle_ms: u16::MAX,
            hold_trigger_on_release: true,
            hold_trigger_mask: u64::MAX,
        }),
        RpcRequest::SetCombo(ComboDef {
            id: u8::MAX,
            enabled: true,
            layer_mask: u8::MAX,
            timeout_ms: u16::MAX,
            keys: ComboKeys::from_slice(&[u8::MAX; 4]).unwrap(),
            action: worst_action,
        }),
        RpcRequest::SetPowerPolicy(PowerPolicy {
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
        }),
        RpcRequest::SetDonglePower(DonglePower {
            short_idle_ms: u32::MAX,
            deep_idle_ms: u32::MAX,
            sleep_timeout_ms: u32::MAX,
            short_idle_subrate: u16::MAX,
            deep_idle_subrate: u16::MAX,
        }),
        RpcRequest::SetDisplay(DisplaySettings {
            screen: u8::MAX,
            brightness_pct: u8::MAX,
            off_after_min: u8::MAX,
            host_names: core::array::from_fn(|_| "~".repeat(HOST_NAME_LEN).parse().unwrap()),
            layer_names: core::array::from_fn(|_| "~".repeat(LAYER_NAME_LEN).parse().unwrap()),
        }),
    ];
    let longest = worst_requests
        .iter()
        .map(|request| encode_rpc_request(request, &mut buf).unwrap().len())
        .max();
    assert_eq!(longest, Some(RpcRequest::MAX_ENCODED_LEN));
}

#[test]
fn layer_response_size_limits() {
    let mut buf = [0u8; MAX_RPC_PAYLOAD];

    // A full 64-key layer of plain keys fits comfortably.
    let plain = RpcResponse::Layer {
        layer: 0,
        keys: LayerKeys::from_slice(&[Action::key(KeyCode::A); MAX_KEYS]).unwrap(),
    };
    let encoded = encode_rpc_response(&plain, &mut buf).unwrap();
    assert_eq!(encoded.len(), 3 + MAX_KEYS * 3);
    assert_eq!(decode_rpc_response(encoded), Ok(plain));

    // A 42-key Corne layer of worst-case hold-taps still fits.
    let worst_action = Action::hold_tap(0, KeyCode::C_VOL_UP, KeyCode::C_VOL_DN);
    let corne_worst = RpcResponse::Layer {
        layer: 0,
        keys: LayerKeys::from_slice(&[worst_action; 42]).unwrap(),
    };
    let encoded = encode_rpc_response(&corne_worst, &mut buf).unwrap();
    assert_eq!(encoded.len(), 3 + 42 * Action::MAX_ENCODED_LEN);

    // 64 worst-case hold-taps need 643 bytes and are reported, not truncated.
    let oversized = RpcResponse::Layer {
        layer: 0,
        keys: LayerKeys::from_slice(&[worst_action; MAX_KEYS]).unwrap(),
    };
    assert_eq!(
        encode_rpc_response(&oversized, &mut buf),
        Err(CodecError::BufferTooSmall)
    );
}

/// Deterministic xorshift64 generator, so failures reproduce.
fn next_random(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

#[test]
fn arbitrary_bytes_decode_without_panicking_and_reencode_stably() {
    let mut state = 0x5752_454e_0000_0001_u64;
    let mut buf = [0u8; MAX_RPC_PAYLOAD];
    let mut decoded_requests = 0;
    for _ in 0..50_000 {
        let len = (next_random(&mut state) % 40) as usize;
        let mut bytes: Vec<u8> = (0..len).map(|_| next_random(&mut state) as u8).collect();
        // Bias the leading discriminant into range so decoding gets deep.
        if let Some(first) = bytes.first_mut() {
            *first %= 24;
        }

        if let Ok(request) = decode_rpc_request(&bytes) {
            decoded_requests += 1;
            let reencoded = encode_rpc_request(&request, &mut buf).unwrap();
            assert_eq!(decode_rpc_request(reencoded), Ok(request));
        }
        if let Ok(response) = decode_rpc_response(&bytes) {
            let reencoded = encode_rpc_response(&response, &mut buf).unwrap();
            assert_eq!(decode_rpc_response(reencoded).as_ref(), Ok(&response));
        }
        if let Ok(event) = decode_split_event(&bytes) {
            let reencoded = encode_split_event(&event, &mut buf).unwrap();
            assert_eq!(decode_split_event(reencoded), Ok(event));
        }
        if let Ok(command) = decode_split_command(&bytes) {
            let reencoded = encode_split_command(&command, &mut buf).unwrap();
            assert_eq!(decode_split_command(reencoded), Ok(command));
        }
    }
    assert!(
        decoded_requests > 100,
        "generator should reach valid requests"
    );
}
