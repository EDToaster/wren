//! [`handle_rpc_request`]: applies configurator RPC requests to a
//! [`DynamicConfig`].
//!
//! The handler is pure: it reads and edits the config and the
//! [`RpcRuntimeState`] it is given, and tells the firmware what else to do
//! through the returned [`RpcSideEffect`]. The firmware's RPC task is then
//! only transport:
//!
//! 1. Reassemble the request payload
//!    ([`FrameReassembler`](wren_protocol::FrameReassembler)).
//! 2. Refresh [`RpcRuntimeState::status`] from the live state.
//! 3. Call [`handle_rpc_payload`] (bytes in, bytes out) or
//!    [`handle_rpc_request`] (decoded messages).
//! 4. Carry out the [`RpcSideEffect`].
//! 5. Send the response.
//!
//! # Saving
//!
//! `Set*` requests only change the config in RAM and set
//! [`LiveStatus::config_dirty`]. For a side effect that persists the config
//! ([`RpcSideEffect::persists_config`]) the firmware writes it to flash
//! *before* responding and sends [`RpcRuntimeState::finish_persist`] as the
//! response, so a failed write is reported as
//! [`RpcError::StorageError`] rather than as success.

use wren_protocol::{
    BATTERY_UNKNOWN, CodecError, Component, Components, DeviceInfo, LiveStatus, MAX_COMBOS,
    MAX_HOLD_TAP_PROFILES, MAX_LAYERS, OutputMode, PROTOCOL_VERSION, PowerState, RpcError,
    RpcRequest, RpcResponse, decode_rpc_request, encode_rpc_response,
};

use crate::config::{DynamicConfig, validate_display, validate_dongle_power};

/// What the firmware must do after [`handle_rpc_request`] returns.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[must_use = "the side effect of an RPC request must be carried out"]
pub enum RpcSideEffect {
    /// Nothing; just send the response.
    #[default]
    None,
    /// Write the config to flash, then respond with
    /// [`RpcRuntimeState::finish_persist`].
    PersistConfig,
    /// The power policy changed: pass it to
    /// [`PowerManager::apply_policy`](crate::PowerManager::apply_policy) and
    /// [`Debouncer::apply_policy`](crate::Debouncer::apply_policy), and
    /// forward it to the peripheral half.
    ApplyPowerPolicy,
    /// Reboot this board into the UF2 bootloader. If it is the one running
    /// the handler, send the response first.
    EnterBootloader(Component),
    /// Switch the host output preference to this mode
    /// ([`PowerManager::set_output_mode`](crate::PowerManager::set_output_mode)).
    SetOutputMode(OutputMode),
    /// The whole config was replaced by the factory defaults: do both
    /// [`RpcSideEffect::PersistConfig`] and
    /// [`RpcSideEffect::ApplyPowerPolicy`].
    PersistConfigAndApplyPowerPolicy,
}

impl RpcSideEffect {
    /// `true` if the config must be written to flash.
    pub const fn persists_config(self) -> bool {
        matches!(
            self,
            Self::PersistConfig | Self::PersistConfigAndApplyPowerPolicy
        )
    }

    /// `true` if the power policy must be applied again.
    pub const fn applies_power_policy(self) -> bool {
        matches!(
            self,
            Self::ApplyPowerPolicy | Self::PersistConfigAndApplyPowerPolicy
        )
    }
}

/// Runtime facts the RPC handler reports but does not own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct RpcRuntimeState {
    /// Firmware major version, for [`DeviceInfo`].
    pub firmware_major: u8,
    /// Firmware minor version, for [`DeviceInfo`].
    pub firmware_minor: u8,
    /// Firmware patch version, for [`DeviceInfo`].
    pub firmware_patch: u8,
    /// `true` if the firmware was built with the `rc-clock` feature, for
    /// [`DeviceInfo`].
    pub has_rc_clock: bool,
    /// Answer to [`RpcRequest::GetStatus`].
    ///
    /// The firmware keeps it current: see
    /// [`PowerManager::fill_status`](crate::PowerManager::fill_status) and
    /// [`KeymapEngine::active_layer_mask`](crate::KeymapEngine::active_layer_mask).
    /// The handler itself maintains `config_dirty` and `output_mode`.
    pub status: LiveStatus,
    /// Last measured left voltage, or zero if unavailable.
    pub central_battery_mv: u16,
    /// Last measured right voltage, or zero if unavailable.
    pub peripheral_battery_mv: u16,
    /// Answer to [`RpcRequest::GetComponents`], refreshed by the firmware
    /// before each request.
    pub components: Components,
    /// Controller-observed snapshot populated by the firmware on a diagnostics request.
    /// `None` denotes a runtime without diagnostics support, not all links disconnected.
    pub diagnostics: Option<wren_protocol::LinkDiagnostics>,
    /// Reconnect timings populated by the firmware on a reconnect diagnostics
    /// request; `None` denotes a runtime that does not record them.
    pub reconnect: Option<wren_protocol::ReconnectDiagnostics>,
    /// Screen designs the firmware has; 0 without a screen.
    pub screens: u8,
}

impl RpcRuntimeState {
    /// State for firmware version `major.minor.patch`, with a status of
    /// "just booted": active, nothing connected, batteries unknown, config
    /// clean.
    pub const fn new(major: u8, minor: u8, patch: u8, has_rc_clock: bool) -> Self {
        Self {
            firmware_major: major,
            firmware_minor: minor,
            firmware_patch: patch,
            has_rc_clock,
            diagnostics: None,
            central_battery_mv: 0,
            peripheral_battery_mv: 0,
            components: Components {
                local: Component::Left,
                left: true,
                right: false,
            },
            reconnect: None,
            screens: 0,
            status: LiveStatus {
                power_state: PowerState::Active,
                output_mode: OutputMode::Auto,
                usb_connected: false,
                ble_connected: false,
                active_bt_profile: 0,
                split_connected: false,
                active_layer_mask: 1,
                central_battery_pct: BATTERY_UNKNOWN,
                peripheral_battery_pct: BATTERY_UNKNOWN,
                split_subrate_factor: 1,
                config_dirty: false,
            },
        }
    }

    /// The answer to [`RpcRequest::GetDeviceInfo`] for `config`.
    pub const fn device_info(&self, config: &DynamicConfig) -> DeviceInfo {
        DeviceInfo {
            protocol_version: PROTOCOL_VERSION,
            firmware_major: self.firmware_major,
            firmware_minor: self.firmware_minor,
            firmware_patch: self.firmware_patch,
            key_count: config.key_count,
            layer_count: MAX_LAYERS as u8,
            hold_tap_profile_count: MAX_HOLD_TAP_PROFILES as u8,
            combo_count: MAX_COMBOS as u8,
            has_rc_clock: self.has_rc_clock,
        }
    }

    /// Records the outcome of writing the config to flash and returns the
    /// response to send: [`RpcResponse::Ok`] if `stored`, which also clears
    /// `config_dirty`, otherwise [`RpcError::StorageError`].
    pub const fn finish_persist(&mut self, stored: bool) -> RpcResponse {
        if stored {
            self.status.config_dirty = false;
            RpcResponse::Ok
        } else {
            RpcResponse::Error(RpcError::StorageError)
        }
    }
}

/// Handles one RPC request.
///
/// Returns the response to send and the [`RpcSideEffect`] to carry out. A
/// rejected request returns [`RpcResponse::Error`] with
/// [`RpcSideEffect::None`] and leaves `config` and `state` untouched.
///
/// | Request | Response | Side effect |
/// |---|---|---|
/// | `Ping(n)` | `Pong(n)` | `None` |
/// | `GetDeviceInfo` | `DeviceInfo` | `None` |
/// | `GetStatus` | `Status` | `None` |
/// | `GetStatusWithBattery` | `StatusWithBattery` | `None` |
/// | `GetDiagnostics` | `Diagnostics` or `Unsupported` | `None` |
/// | `GetReconnectDiagnostics` | `ReconnectDiagnostics` or `Unsupported` | `None` |
/// | `GetLayer` | `Layer` with `key_count` actions | `None` |
/// | `SetKey` | `Ok` | `None` |
/// | `GetHoldTapProfile` | `HoldTapProfile` | `None` |
/// | `SetHoldTapProfile` | `Ok` | `None` |
/// | `GetCombo` | `Combo` | `None` |
/// | `SetCombo` | `Ok` | `None` |
/// | `GetPowerPolicy` | `PowerPolicy` | `None` |
/// | `SetPowerPolicy` | `Ok` | `ApplyPowerPolicy` |
/// | `SaveConfig` | `Ok` | `PersistConfig` |
/// | `ResetDefaults` | `Ok` | `PersistConfigAndApplyPowerPolicy` |
/// | `SetOutputMode(m)` | `Ok` | `SetOutputMode(m)` |
/// | `EnterBootloader(c)` | `Ok` or `NotConnected` | `EnterBootloader(c)` |
/// | `GetComponents` | `Components` | `None` |
/// | `GetDisplay` | `Display` | `None` |
/// | `SetDisplay` | `Ok` | `None` |
/// | `GetDonglePower` | `DonglePower` or `Unsupported` | `None` |
/// | `SetDonglePower` | `Ok` or `Unsupported` | `ApplyPowerPolicy` |
///
/// The `Set*` config requests take effect in RAM at once and set
/// `config_dirty`; the [`KeymapEngine`](crate::KeymapEngine) picks the
/// change up on the next key event because it reads the config on every
/// call. `ResetDefaults` replaces the config with
/// [`DynamicConfig::corne_default`]. `SetDisplay` accepts a screen index
/// below [`RpcRuntimeState::screens`], or 0 without a screen; the firmware
/// applies the new settings when it sees `config.display` change.
pub fn handle_rpc_request(
    req: RpcRequest,
    config: &mut DynamicConfig,
    state: &mut RpcRuntimeState,
) -> (RpcResponse, RpcSideEffect) {
    match try_handle(req, config, state) {
        Ok(handled) => handled,
        Err(error) => (RpcResponse::Error(error), RpcSideEffect::None),
    }
}

fn try_handle(
    req: RpcRequest,
    config: &mut DynamicConfig,
    state: &mut RpcRuntimeState,
) -> Result<(RpcResponse, RpcSideEffect), RpcError> {
    let mut effect = RpcSideEffect::None;
    let response = match req {
        RpcRequest::Ping(value) => RpcResponse::Pong(value),
        RpcRequest::GetDeviceInfo => RpcResponse::DeviceInfo(state.device_info(config)),
        RpcRequest::GetStatus => RpcResponse::Status(state.status),
        RpcRequest::GetStatusWithBattery => RpcResponse::StatusWithBattery {
            status: state.status,
            central_battery_mv: state.central_battery_mv,
            peripheral_battery_mv: state.peripheral_battery_mv,
        },
        RpcRequest::GetDiagnostics => {
            RpcResponse::Diagnostics(state.diagnostics.ok_or(RpcError::Unsupported)?)
        }
        RpcRequest::GetReconnectDiagnostics => {
            RpcResponse::ReconnectDiagnostics(state.reconnect.ok_or(RpcError::Unsupported)?)
        }
        RpcRequest::GetLayer { layer } => RpcResponse::Layer {
            layer,
            keys: config.layer_keys(layer)?,
        },
        RpcRequest::SetKey {
            layer,
            key_index,
            action,
        } => {
            config.set_key(layer, key_index, action)?;
            state.status.config_dirty = true;
            RpcResponse::Ok
        }
        RpcRequest::GetHoldTapProfile { id } => {
            RpcResponse::HoldTapProfile(config.hold_tap_profile(id)?)
        }
        RpcRequest::SetHoldTapProfile(profile) => {
            config.set_hold_tap_profile(profile)?;
            state.status.config_dirty = true;
            RpcResponse::Ok
        }
        RpcRequest::GetCombo { id } => RpcResponse::Combo(config.combo(id)?.clone()),
        RpcRequest::SetCombo(combo) => {
            config.set_combo(combo)?;
            state.status.config_dirty = true;
            RpcResponse::Ok
        }
        RpcRequest::GetPowerPolicy => RpcResponse::PowerPolicy(config.power_policy),
        RpcRequest::SetPowerPolicy(policy) => {
            config.set_power_policy(policy)?;
            state.status.config_dirty = true;
            effect = RpcSideEffect::ApplyPowerPolicy;
            RpcResponse::Ok
        }
        RpcRequest::SaveConfig => {
            effect = RpcSideEffect::PersistConfig;
            RpcResponse::Ok
        }
        RpcRequest::ResetDefaults => {
            *config = DynamicConfig::corne_default();
            // Flash still holds the old config until the write succeeds.
            state.status.config_dirty = true;
            effect = RpcSideEffect::PersistConfigAndApplyPowerPolicy;
            RpcResponse::Ok
        }
        RpcRequest::SetOutputMode(mode) => {
            state.status.output_mode = mode;
            effect = RpcSideEffect::SetOutputMode(mode);
            RpcResponse::Ok
        }
        RpcRequest::EnterBootloader(component) => {
            if !state.components.contains(component) {
                return Err(RpcError::NotConnected);
            }
            effect = RpcSideEffect::EnterBootloader(component);
            RpcResponse::Ok
        }
        RpcRequest::GetComponents => RpcResponse::Components(state.components),
        RpcRequest::GetDisplay => RpcResponse::Display {
            screens: state.screens,
            settings: config.display.clone(),
        },
        RpcRequest::SetDisplay(settings) => {
            validate_display(&settings)?;
            if settings.screen >= state.screens.max(1) {
                return Err(RpcError::InvalidParameter);
            }
            config.display = settings;
            state.status.config_dirty = true;
            RpcResponse::Ok
        }
        RpcRequest::GetDonglePower | RpcRequest::SetDonglePower(_)
            if state.components.local != Component::Dongle =>
        {
            return Err(RpcError::Unsupported);
        }
        RpcRequest::GetDonglePower => RpcResponse::DonglePower(config.dongle_power),
        RpcRequest::SetDonglePower(power) => {
            validate_dongle_power(&power)?;
            config.dongle_power = power;
            state.status.config_dirty = true;
            effect = RpcSideEffect::ApplyPowerPolicy;
            RpcResponse::Ok
        }
    };
    Ok((response, effect))
}

/// Handles one RPC request in wire form: decodes `request`, calls
/// [`handle_rpc_request`] and encodes the response into `response_buf`.
///
/// Returns the encoded response and the side effect. `request` is one
/// complete reassembled payload. A `response_buf` of
/// [`MAX_RPC_PAYLOAD`](wren_protocol::MAX_RPC_PAYLOAD) bytes fits every
/// response of a keyboard with up to 50 keys.
///
/// Failures become responses, so there is always something to send:
///
/// - A request that does not decode is answered with
///   [`RpcError::CodecError`].
/// - A response that does not fit `response_buf` is replaced by
///   [`RpcError::CodecError`]. The request was still carried out, so the
///   returned side effect still applies.
/// - If not even that fits (fewer than 2 bytes), the returned slice is
///   empty.
pub fn handle_rpc_payload<'a>(
    request: &[u8],
    config: &mut DynamicConfig,
    state: &mut RpcRuntimeState,
    response_buf: &'a mut [u8],
) -> (&'a [u8], RpcSideEffect) {
    let (response, effect) = match decode_rpc_request(request) {
        Ok(request) => handle_rpc_request(request, config, state),
        Err(_) => (
            RpcResponse::Error(RpcError::CodecError),
            RpcSideEffect::None,
        ),
    };
    (encode_response_or_error(&response, response_buf), effect)
}

/// Encodes `response` into `buf`, falling back to
/// [`RpcError::CodecError`] and then to an empty slice if it does not fit.
///
/// Use it to encode [`RpcRuntimeState::finish_persist`].
pub fn encode_response_or_error<'a>(response: &RpcResponse, buf: &'a mut [u8]) -> &'a [u8] {
    let encoded_len = |response: &RpcResponse, buf: &mut [u8]| -> Result<usize, CodecError> {
        encode_rpc_response(response, buf).map(|encoded| encoded.len())
    };
    let len = encoded_len(response, buf)
        .or_else(|_| encoded_len(&RpcResponse::Error(RpcError::CodecError), buf))
        .unwrap_or(0);
    &buf[..len]
}

#[cfg(test)]
mod tests;
