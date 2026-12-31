//! End-to-end RPC tests: the bytes a configurator puts on the wire, through
//! `wren-protocol` framing and `postcard`, into the handler, and back.
//!
//! Each request travels the way the firmware sees it:
//!
//! ```text
//! host:     RpcRequest -> postcard -> chunks (USB Raw HID or BLE GATT)
//! firmware: FrameReassembler -> handle_rpc_payload -> side effect
//!           -> (flash write) -> response chunks
//! host:     FrameReassembler -> postcard -> RpcResponse
//! ```

use wren_core::protocol::framing::{self, FrameReassembler};
use wren_core::protocol::{
    Action, ComboDef, ComboKeys, Component, DisplaySettings, HOST_NAME_LEN, HoldTapFlavor,
    HoldTapProfile, KeyCode, LAYER_NAME_LEN, LiveStatus, MAX_RPC_PAYLOAD, Modifiers, OutputMode,
    PowerPolicy, RpcError, RpcRequest, RpcResponse, USB_RAW_HID_REPORT_SIZE, decode_rpc_response,
    encode_rpc_request,
};
use wren_core::{
    DynamicConfig, RpcRuntimeState, RpcSideEffect, encode_response_or_error, handle_rpc_payload,
};

/// How chunks travel between the host and the keyboard.
#[derive(Clone, Copy, Debug)]
enum Transport {
    /// Zero-padded 64-byte USB Raw HID reports.
    UsbRawHid,
    /// GATT writes / notifications at this ATT MTU.
    Ble { att_mtu: usize },
}

impl Transport {
    /// Sends `payload` as chunks into `reassembler` and returns the message
    /// that comes out at the other end.
    fn transfer(self, msg_id: u8, payload: &[u8], reassembler: &mut FrameReassembler) -> Vec<u8> {
        let mut wire: Vec<Vec<u8>> = Vec::new();
        match self {
            Self::UsbRawHid => {
                for report in framing::hid_reports(msg_id, payload).unwrap() {
                    assert_eq!(report.len(), USB_RAW_HID_REPORT_SIZE);
                    wire.push(report.to_vec());
                }
            }
            Self::Ble { att_mtu } => {
                let mtu = framing::ble_chunk_size(att_mtu);
                for chunk in framing::chunks(msg_id, payload, mtu).unwrap() {
                    let mut buf = vec![0u8; mtu];
                    let len = chunk.write_to(&mut buf).unwrap();
                    buf.truncate(len);
                    wire.push(buf);
                }
            }
        }

        let (last, rest) = wire.split_last().expect("at least one chunk");
        for chunk in rest {
            assert_eq!(reassembler.push(chunk), Ok(None));
        }
        let (received_id, received) = reassembler
            .push(last)
            .expect("valid chunk")
            .expect("last chunk completes the message");
        assert_eq!(received_id, msg_id);
        assert_eq!(received, payload);
        received.to_vec()
    }
}

/// The flash the firmware persists the config to.
#[derive(Default)]
struct Flash {
    stored: Option<Vec<u8>>,
    /// Makes the next write fail.
    fail_next_write: bool,
}

impl Flash {
    fn write(&mut self, config: &DynamicConfig) -> bool {
        if core::mem::take(&mut self.fail_next_write) {
            return false;
        }
        let mut buf = [0u8; DynamicConfig::MAX_ENCODED_LEN];
        self.stored = Some(config.encode(&mut buf).unwrap().to_vec());
        true
    }

    /// What the firmware would load on the next boot.
    fn load(&self) -> DynamicConfig {
        match &self.stored {
            Some(bytes) => DynamicConfig::decode(bytes).unwrap(),
            None => DynamicConfig::corne_default(),
        }
    }
}

/// A keyboard and a configurator connected over `transport`.
struct Session {
    transport: Transport,
    config: DynamicConfig,
    state: RpcRuntimeState,
    flash: Flash,
    /// Side effects other than persisting, in the order they were returned.
    effects: Vec<RpcSideEffect>,
    keyboard_rx: FrameReassembler,
    host_rx: FrameReassembler,
    next_msg_id: u8,
}

impl Session {
    fn new(transport: Transport) -> Self {
        Self {
            transport,
            config: DynamicConfig::corne_default(),
            state: RpcRuntimeState::new(0, 1, 0, false),
            flash: Flash::default(),
            effects: Vec::new(),
            keyboard_rx: FrameReassembler::new(),
            host_rx: FrameReassembler::new(),
            next_msg_id: 0xFE,
        }
    }

    /// One full request / response exchange, as the firmware's RPC task
    /// performs it.
    fn call(&mut self, request: &RpcRequest) -> RpcResponse {
        let mut buf = [0u8; RpcRequest::MAX_ENCODED_LEN];
        let request_bytes = encode_rpc_request(request, &mut buf).unwrap();
        self.call_raw(request_bytes)
    }

    /// As [`Session::call`], for an arbitrary request payload.
    fn call_raw(&mut self, request_bytes: &[u8]) -> RpcResponse {
        let msg_id = self.next_msg_id;
        self.next_msg_id = self.next_msg_id.wrapping_add(1);

        // Host -> keyboard.
        let received = self
            .transport
            .transfer(msg_id, request_bytes, &mut self.keyboard_rx);

        // Keyboard: handle, then carry out the side effect.
        let mut response_buf = [0u8; MAX_RPC_PAYLOAD];
        let (response_bytes, effect) = handle_rpc_payload(
            &received,
            &mut self.config,
            &mut self.state,
            &mut response_buf,
        );
        let mut response_bytes = response_bytes.to_vec();
        if effect.persists_config() {
            let stored = self.flash.write(&self.config);
            let outcome = self.state.finish_persist(stored);
            let mut buf = [0u8; 8];
            response_bytes = encode_response_or_error(&outcome, &mut buf).to_vec();
        }
        if effect != RpcSideEffect::None && effect != RpcSideEffect::PersistConfig {
            self.effects.push(effect);
        }

        // Keyboard -> host, echoing the message id.
        let received = self
            .transport
            .transfer(msg_id, &response_bytes, &mut self.host_rx);
        decode_rpc_response(&received).unwrap()
    }

    fn status(&mut self) -> LiveStatus {
        match self.call(&RpcRequest::GetStatus) {
            RpcResponse::Status(status) => status,
            other => panic!("unexpected response {other:?}"),
        }
    }

    fn layer(&mut self, layer: u8) -> Vec<Action> {
        match self.call(&RpcRequest::GetLayer { layer }) {
            RpcResponse::Layer {
                layer: echoed,
                keys,
            } => {
                assert_eq!(echoed, layer);
                keys.to_vec()
            }
            other => panic!("unexpected response {other:?}"),
        }
    }
}

/// Every transport the firmware offers: USB, BLE at the default ATT MTU
/// (16-byte chunk payloads), a mid-sized MTU and the largest one.
const TRANSPORTS: [Transport; 4] = [
    Transport::UsbRawHid,
    Transport::Ble { att_mtu: 23 },
    Transport::Ble { att_mtu: 65 },
    Transport::Ble { att_mtu: 247 },
];

#[test]
fn largest_set_display_crosses_every_transport() {
    // A board without a screen takes only screen 0.
    let settings = DisplaySettings {
        screen: 0,
        host_names: core::array::from_fn(|_| "~".repeat(HOST_NAME_LEN).parse().unwrap()),
        layer_names: core::array::from_fn(|_| "~".repeat(LAYER_NAME_LEN).parse().unwrap()),
        ..DisplaySettings::default()
    };
    let mut buf = [0u8; RpcRequest::MAX_ENCODED_LEN];
    let request = RpcRequest::SetDisplay(settings.clone());
    assert_eq!(
        encode_rpc_request(&request, &mut buf).unwrap().len(),
        RpcRequest::MAX_ENCODED_LEN
    );
    for transport in TRANSPORTS {
        let mut session = Session::new(transport);
        assert_eq!(session.call(&request), RpcResponse::Ok, "{transport:?}");
        assert_eq!(
            session.call(&RpcRequest::GetDisplay),
            RpcResponse::Display {
                screens: 0,
                settings: settings.clone(),
            },
            "{transport:?}"
        );
    }
}

#[test]
fn get_layer_returns_the_factory_keymap_over_every_transport() {
    for transport in TRANSPORTS {
        let mut session = Session::new(transport);
        let factory = DynamicConfig::corne_default();

        for layer in 0..8u8 {
            let keys = session.layer(layer);
            assert_eq!(keys.len(), 42, "{transport:?}");
            assert_eq!(keys, factory.layers[usize::from(layer)][..42]);
        }

        // Spot checks of the factory layout.
        let base = session.layer(0);
        assert_eq!(base[0], Action::key(KeyCode::ESC));
        assert_eq!(base[16], Action::hold_tap(0, KeyCode::LGUI, KeyCode::F));
        assert_eq!(base[19], Action::hold_tap(1, KeyCode::LGUI, KeyCode::J));
        assert_eq!(base[37], Action::MomentaryLayer(2));
        assert_eq!(base[40], Action::MomentaryLayer(1));
        let nav = session.layer(1);
        assert_eq!(
            nav[31],
            Action::key_with_mods(KeyCode::N9, Modifiers::LSHIFT)
        );
        assert_eq!(nav[35], Action::key(KeyCode::C_PLAY_PAUSE));

        assert!(session.effects.is_empty());
    }
}

#[test]
fn ping_device_info_and_status() {
    for transport in TRANSPORTS {
        let mut session = Session::new(transport);

        assert_eq!(
            session.call(&RpcRequest::Ping(0x1234_5678)),
            RpcResponse::Pong(0x1234_5678)
        );

        let RpcResponse::DeviceInfo(info) = session.call(&RpcRequest::GetDeviceInfo) else {
            panic!("expected device info");
        };
        assert_eq!(info.protocol_version, 1);
        assert_eq!(
            (
                info.firmware_major,
                info.firmware_minor,
                info.firmware_patch
            ),
            (0, 1, 0)
        );
        assert_eq!(info.key_count, 42);
        assert_eq!(info.layer_count, 8);
        assert_eq!(info.hold_tap_profile_count, 8);
        assert_eq!(info.combo_count, 16);
        assert!(!info.has_rc_clock);

        // The firmware refreshes the live status before each request.
        session.state.status.active_layer_mask = 0b0000_0011;
        session.state.status.central_battery_pct = 91;
        let status = session.status();
        assert_eq!(status.active_layer_mask, 0b0000_0011);
        assert_eq!(status.central_battery_pct, 91);
        assert!(!status.config_dirty);
    }
}

#[test]
fn set_key_then_save_config_survives_a_reboot() {
    for transport in TRANSPORTS {
        let mut session = Session::new(transport);
        let action = Action::layer_tap(1, 2, KeyCode::SPACE);

        assert_eq!(
            session.call(&RpcRequest::SetKey {
                layer: 0,
                key_index: 38,
                action,
            }),
            RpcResponse::Ok
        );
        assert_eq!(session.layer(0)[38], action);
        assert!(session.status().config_dirty);
        assert_eq!(
            session.flash.load(),
            DynamicConfig::corne_default(),
            "nothing is written before SaveConfig"
        );

        assert_eq!(session.call(&RpcRequest::SaveConfig), RpcResponse::Ok);
        assert!(!session.status().config_dirty);

        let reloaded = session.flash.load();
        assert_eq!(reloaded, session.config);
        assert_eq!(reloaded.action_at(0, 38), action);
        assert!(session.effects.is_empty());
    }
}

#[test]
fn bt_disconnect_keys_round_trip_and_are_validated() {
    for transport in TRANSPORTS {
        let mut session = Session::new(transport);

        for profile in 0..=3u8 {
            assert_eq!(
                session.call(&RpcRequest::SetKey {
                    layer: 1,
                    key_index: 36 + profile,
                    action: Action::BtDisconnect(profile),
                }),
                RpcResponse::Ok,
                "profile {profile} over {transport:?}"
            );
        }
        let nav = session.layer(1);
        for profile in 0..=3u8 {
            assert_eq!(
                nav[usize::from(36 + profile)],
                Action::BtDisconnect(profile)
            );
        }

        // A profile slot that does not exist is rejected.
        assert_eq!(
            session.call(&RpcRequest::SetKey {
                layer: 1,
                key_index: 40,
                action: Action::BtDisconnect(4),
            }),
            RpcResponse::Error(RpcError::InvalidParameter)
        );
        assert_eq!(session.layer(1)[40], Action::Transparent);

        assert_eq!(session.call(&RpcRequest::SaveConfig), RpcResponse::Ok);
        let reloaded = session.flash.load();
        assert_eq!(reloaded, session.config);
        assert_eq!(reloaded.action_at(1, 39), Action::BtDisconnect(3));
    }
}

#[test]
fn save_config_reports_a_failed_flash_write() {
    let mut session = Session::new(Transport::UsbRawHid);
    assert_eq!(
        session.call(&RpcRequest::SetKey {
            layer: 2,
            key_index: 5,
            action: Action::key(KeyCode::N0),
        }),
        RpcResponse::Ok
    );

    session.flash.fail_next_write = true;
    assert_eq!(
        session.call(&RpcRequest::SaveConfig),
        RpcResponse::Error(RpcError::StorageError)
    );
    assert!(session.status().config_dirty, "still unsaved");
    assert!(session.flash.stored.is_none());

    assert_eq!(session.call(&RpcRequest::SaveConfig), RpcResponse::Ok);
    assert!(!session.status().config_dirty);
    assert_eq!(session.flash.load(), session.config);
}

#[test]
fn set_hold_tap_profile_round_trips() {
    for transport in TRANSPORTS {
        let mut session = Session::new(transport);

        // The factory `hml` profile, exactly as in `corne.keymap`.
        let hml = HoldTapProfile {
            id: 0,
            flavor: HoldTapFlavor::Balanced,
            tapping_term_ms: 280,
            quick_tap_ms: 175,
            require_prior_idle_ms: 150,
            hold_trigger_on_release: true,
            hold_trigger_mask: 0x0000_038f_c0fc_0fc0,
        };
        assert_eq!(
            session.call(&RpcRequest::GetHoldTapProfile { id: 0 }),
            RpcResponse::HoldTapProfile(hml)
        );

        // A profile with every field at its widest encoding.
        let custom = HoldTapProfile {
            id: 7,
            flavor: HoldTapFlavor::TapPreferred,
            tapping_term_ms: u16::MAX,
            quick_tap_ms: u16::MAX,
            require_prior_idle_ms: u16::MAX,
            hold_trigger_on_release: true,
            hold_trigger_mask: u64::MAX,
        };
        assert_eq!(
            session.call(&RpcRequest::SetHoldTapProfile(custom)),
            RpcResponse::Ok
        );
        assert_eq!(
            session.call(&RpcRequest::GetHoldTapProfile { id: 7 }),
            RpcResponse::HoldTapProfile(custom)
        );
        assert_eq!(
            session.call(&RpcRequest::GetHoldTapProfile { id: 0 }),
            RpcResponse::HoldTapProfile(hml),
            "other slots are untouched"
        );
        assert!(session.status().config_dirty);

        assert_eq!(session.call(&RpcRequest::SaveConfig), RpcResponse::Ok);
        assert_eq!(session.flash.load().hold_tap_profile(7), Ok(custom));
        assert!(session.effects.is_empty());
    }
}

#[test]
fn set_combo_round_trips() {
    for transport in TRANSPORTS {
        let mut session = Session::new(transport);
        let combo = ComboDef {
            id: 15,
            enabled: true,
            layer_mask: 0b0000_0001,
            timeout_ms: 40,
            keys: ComboKeys::from_slice(&[3, 4, 15, 16]).unwrap(),
            action: Action::key(KeyCode::ESC),
        };

        assert_eq!(
            session.call(&RpcRequest::SetCombo(combo.clone())),
            RpcResponse::Ok
        );
        assert_eq!(
            session.call(&RpcRequest::GetCombo { id: 15 }),
            RpcResponse::Combo(combo.clone())
        );
        assert_eq!(session.call(&RpcRequest::SaveConfig), RpcResponse::Ok);
        assert_eq!(session.flash.load().combo(15), Ok(&combo));
    }
}

#[test]
fn set_power_policy_is_applied_and_saved() {
    for transport in TRANSPORTS {
        let mut session = Session::new(transport);
        assert_eq!(
            session.call(&RpcRequest::GetPowerPolicy),
            RpcResponse::PowerPolicy(PowerPolicy::DEFAULT)
        );

        let policy = PowerPolicy {
            short_idle_ms: 3_000,
            deep_idle_ms: 45_000,
            sleep_timeout_ms: 1_800_000,
            short_idle_subrate: 6,
            deep_idle_subrate: 24,
            split_tx_power_dbm: -12,
            host_tx_power_dbm: 4,
            battery_report_interval_s: 120,
            debounce_press_ms: 0,
            debounce_release_ms: 8,
        };
        assert_eq!(
            session.call(&RpcRequest::SetPowerPolicy(policy)),
            RpcResponse::Ok
        );
        assert_eq!(session.effects, [RpcSideEffect::ApplyPowerPolicy]);
        assert_eq!(
            session.call(&RpcRequest::GetPowerPolicy),
            RpcResponse::PowerPolicy(policy)
        );
        assert!(session.status().config_dirty);

        assert_eq!(session.call(&RpcRequest::SaveConfig), RpcResponse::Ok);
        assert_eq!(session.flash.load().power_policy, policy);
        assert!(!session.status().config_dirty);
    }
}

#[test]
fn invalid_inputs_are_rejected_and_change_nothing() {
    let key = Action::key(KeyCode::A);
    let combo = |id, keys: &[u8]| ComboDef {
        id,
        enabled: true,
        layer_mask: ComboDef::ALL_LAYERS,
        timeout_ms: 50,
        keys: ComboKeys::from_slice(keys).unwrap(),
        action: key,
    };
    let policy = PowerPolicy::DEFAULT;
    let profile = DynamicConfig::corne_default().hold_tap_profiles[0];

    let cases = [
        (RpcRequest::GetLayer { layer: 8 }, RpcError::InvalidLayer),
        (
            RpcRequest::SetKey {
                layer: 8,
                key_index: 0,
                action: key,
            },
            RpcError::InvalidLayer,
        ),
        (
            RpcRequest::SetKey {
                layer: 0,
                key_index: 42,
                action: key,
            },
            RpcError::InvalidKeyIndex,
        ),
        (
            RpcRequest::SetKey {
                layer: 0,
                key_index: 0,
                action: Action::MomentaryLayer(8),
            },
            RpcError::InvalidLayer,
        ),
        (
            RpcRequest::SetKey {
                layer: 0,
                key_index: 0,
                action: Action::hold_tap(8, KeyCode::LGUI, KeyCode::F),
            },
            RpcError::InvalidProfileId,
        ),
        (
            RpcRequest::GetHoldTapProfile { id: 8 },
            RpcError::InvalidProfileId,
        ),
        (
            RpcRequest::SetHoldTapProfile(HoldTapProfile { id: 8, ..profile }),
            RpcError::InvalidProfileId,
        ),
        (RpcRequest::GetCombo { id: 16 }, RpcError::InvalidComboId),
        (
            RpcRequest::SetCombo(combo(16, &[1, 2])),
            RpcError::InvalidComboId,
        ),
        (
            RpcRequest::SetCombo(combo(0, &[1])),
            RpcError::InvalidParameter,
        ),
        (
            RpcRequest::SetCombo(combo(0, &[1, 60])),
            RpcError::InvalidKeyIndex,
        ),
        (
            RpcRequest::SetPowerPolicy(PowerPolicy {
                split_tx_power_dbm: 1,
                ..policy
            }),
            RpcError::InvalidParameter,
        ),
        (
            RpcRequest::SetPowerPolicy(PowerPolicy {
                host_tx_power_dbm: 9,
                ..policy
            }),
            RpcError::InvalidParameter,
        ),
        (
            RpcRequest::SetPowerPolicy(PowerPolicy {
                short_idle_subrate: 0,
                ..policy
            }),
            RpcError::InvalidParameter,
        ),
        (
            RpcRequest::SetPowerPolicy(PowerPolicy {
                deep_idle_subrate: 501,
                ..policy
            }),
            RpcError::InvalidParameter,
        ),
        (
            RpcRequest::SetPowerPolicy(PowerPolicy {
                short_idle_ms: policy.deep_idle_ms,
                ..policy
            }),
            RpcError::InvalidParameter,
        ),
        (
            RpcRequest::SetPowerPolicy(PowerPolicy {
                sleep_timeout_ms: policy.deep_idle_ms,
                ..policy
            }),
            RpcError::InvalidParameter,
        ),
        (
            RpcRequest::SetPowerPolicy(PowerPolicy {
                debounce_press_ms: 51,
                ..policy
            }),
            RpcError::InvalidParameter,
        ),
        (
            RpcRequest::SetPowerPolicy(PowerPolicy {
                debounce_release_ms: 101,
                ..policy
            }),
            RpcError::InvalidParameter,
        ),
        (
            RpcRequest::SetPowerPolicy(PowerPolicy {
                battery_report_interval_s: 9,
                ..policy
            }),
            RpcError::InvalidParameter,
        ),
    ];

    for transport in TRANSPORTS {
        let mut session = Session::new(transport);
        for (request, error) in &cases {
            assert_eq!(
                session.call(request),
                RpcResponse::Error(*error),
                "{request:?} over {transport:?}"
            );
        }
        assert_eq!(session.config, DynamicConfig::corne_default());
        assert!(!session.status().config_dirty);
        assert!(session.effects.is_empty());
        assert!(session.flash.stored.is_none());
    }
}

#[test]
fn malformed_request_payloads_get_a_codec_error() {
    for transport in TRANSPORTS {
        let mut session = Session::new(transport);

        let mut buf = [0u8; RpcRequest::MAX_ENCODED_LEN];
        let valid = encode_rpc_request(
            &RpcRequest::SetKey {
                layer: 0,
                key_index: 0,
                action: Action::key(KeyCode::B),
            },
            &mut buf,
        )
        .unwrap()
        .to_vec();
        let mut trailing = valid.clone();
        trailing.push(0x55);

        let payloads: [&[u8]; 5] = [
            &[],
            &[0xFF],
            &valid[..valid.len() - 1],
            &trailing,
            &[0xAA; 100],
        ];
        for payload in payloads {
            assert_eq!(
                session.call_raw(payload),
                RpcResponse::Error(RpcError::CodecError),
                "{payload:?} over {transport:?}"
            );
        }
        assert_eq!(session.config, DynamicConfig::corne_default());

        // The link still works afterwards.
        assert_eq!(session.call_raw(&valid), RpcResponse::Ok);
        assert_eq!(session.layer(0)[0], Action::key(KeyCode::B));
    }
}

#[test]
fn reset_defaults_output_mode_and_bootloader() {
    for transport in TRANSPORTS {
        let mut session = Session::new(transport);
        let policy = PowerPolicy {
            sleep_timeout_ms: 0,
            ..PowerPolicy::DEFAULT
        };
        assert_eq!(
            session.call(&RpcRequest::SetKey {
                layer: 3,
                key_index: 0,
                action: Action::Bootloader,
            }),
            RpcResponse::Ok
        );
        assert_eq!(
            session.call(&RpcRequest::SetPowerPolicy(policy)),
            RpcResponse::Ok
        );
        assert_eq!(session.call(&RpcRequest::SaveConfig), RpcResponse::Ok);
        assert_ne!(session.flash.load(), DynamicConfig::corne_default());

        // ResetDefaults restores RAM and flash, and re-applies the policy.
        assert_eq!(session.call(&RpcRequest::ResetDefaults), RpcResponse::Ok);
        assert_eq!(session.config, DynamicConfig::corne_default());
        assert_eq!(session.flash.load(), DynamicConfig::corne_default());
        assert!(!session.status().config_dirty);
        assert_eq!(session.layer(3)[0], Action::Transparent);

        assert_eq!(
            session.call(&RpcRequest::SetOutputMode(OutputMode::Ble)),
            RpcResponse::Ok
        );
        assert_eq!(session.status().output_mode, OutputMode::Ble);

        assert_eq!(
            session.call(&RpcRequest::EnterBootloader(Component::Left)),
            RpcResponse::Ok
        );

        assert_eq!(
            session.effects,
            [
                RpcSideEffect::ApplyPowerPolicy,
                RpcSideEffect::PersistConfigAndApplyPowerPolicy,
                RpcSideEffect::SetOutputMode(OutputMode::Ble),
                RpcSideEffect::EnterBootloader(Component::Left),
            ]
        );
    }
}

#[test]
fn worst_case_layer_response_spans_many_chunks_and_still_arrives() {
    // 42 hold-taps with consumer key codes make a 423-byte response: 8 USB
    // reports. The default ATT MTU of 23 carries at most 16 x 16 = 256 bytes
    // per message, so BLE needs a negotiated MTU for this
    // (`BLE_MIN_ATT_MTU_FOR_MAX_RPC_PAYLOAD`) and is tested from MTU 65 up.
    assert_eq!(
        framing::max_message_len(framing::ble_chunk_size(23)),
        Ok(256)
    );
    assert_eq!(
        framing::chunks(0, &[0; 423], framing::ble_chunk_size(23)).err(),
        Some(framing::FrameError::MessageTooLarge)
    );
    let widest = Action::HoldTap {
        profile_id: 7,
        hold_code: KeyCode::C_PLAY_PAUSE,
        hold_mods: Modifiers::ALL,
        tap_code: KeyCode::C_VOL_UP,
        tap_mods: Modifiers::ALL,
    };
    for transport in [
        Transport::UsbRawHid,
        Transport::Ble { att_mtu: 65 },
        Transport::Ble { att_mtu: 247 },
    ] {
        let mut session = Session::new(transport);
        for key_index in 0..42 {
            let request = RpcRequest::SetKey {
                layer: 4,
                key_index,
                action: widest,
            };
            assert_eq!(session.call(&request), RpcResponse::Ok);
        }
        assert_eq!(session.layer(4), vec![widest; 42]);

        assert_eq!(session.call(&RpcRequest::SaveConfig), RpcResponse::Ok);
        assert_eq!(session.flash.load(), session.config);
    }
}
