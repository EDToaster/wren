//! Configurator RPC messages carried over USB Raw HID and BLE GATT.
//!
//! Each message is `postcard`-encoded and split into chunks by
//! [`framing`](crate::framing). The response echoes the request's `msg_id`.

use core::fmt;

use serde::{Deserialize, Serialize};

use crate::action::{Action, ComboDef, HoldTapProfile};
use crate::constants::MAX_KEYS;
use crate::device::{
    Component, Components, DeviceInfo, LinkDiagnostics, LiveStatus, ReconnectDiagnostics,
};
use crate::display::DisplaySettings;
use crate::power::{DonglePower, OutputMode, PowerPolicy};

/// The actions of one layer, indexed by key position.
pub type LayerKeys = heapless::Vec<Action, MAX_KEYS>;

/// A request from the configurator to the keyboard.
///
/// [`RpcRequest::SetDisplay`] is the largest variant in memory, for the same
/// reason as [`RpcResponse::Layer`].
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[allow(clippy::large_enum_variant)]
pub enum RpcRequest {
    /// `0`: liveness check; answered by [`RpcResponse::Pong`] with the same
    /// value.
    Ping(u32),
    /// `1`: read [`DeviceInfo`].
    GetDeviceInfo,
    /// `2`: read [`LiveStatus`].
    GetStatus,
    /// `3`: read every action of a layer.
    GetLayer {
        /// Layer index.
        layer: u8,
    },
    /// `4`: change one key of the RAM config.
    SetKey {
        /// Layer index.
        layer: u8,
        /// Key position within the layer.
        key_index: u8,
        /// New action for the key.
        action: Action,
    },
    /// `5`: read a hold-tap profile.
    GetHoldTapProfile {
        /// Profile slot.
        id: u8,
    },
    /// `6`: replace the hold-tap profile in slot `id`.
    SetHoldTapProfile(HoldTapProfile),
    /// `7`: read a combo.
    GetCombo {
        /// Combo slot.
        id: u8,
    },
    /// `8`: replace the combo in slot `id`.
    SetCombo(ComboDef),
    /// `9`: read the [`PowerPolicy`].
    GetPowerPolicy,
    /// `10`: replace the [`PowerPolicy`].
    SetPowerPolicy(PowerPolicy),
    /// `11`: persist the active dynamic config to internal flash.
    SaveConfig,
    /// `12`: restore the factory Corne defaults in RAM and flash.
    ResetDefaults,
    /// `13`: set the host output preference.
    SetOutputMode(OutputMode),
    /// `14`: reboot one board into the UF2 bootloader. Fails with
    /// [`RpcError::NotConnected`] if it cannot be reached.
    EnterBootloader(Component),
    /// `15`: read a snapshot of link, queue and power diagnostics.
    GetDiagnostics,
    /// `16`: read how fast this boot reached a host.
    GetReconnectDiagnostics,
    /// `17`: read status and both battery voltages in one snapshot.
    GetStatusWithBattery,
    /// `18`: read which boards are connected.
    GetComponents,
    /// `19`: read the [`DisplaySettings`] and how many screens there are.
    GetDisplay,
    /// `20`: replace the [`DisplaySettings`] in RAM; they apply at once and
    /// are saved by [`RpcRequest::SaveConfig`].
    SetDisplay(DisplaySettings),
    /// `21`: read the [`DonglePower`]. Fails with [`RpcError::Unsupported`]
    /// without a dongle.
    GetDonglePower,
    /// `22`: replace the [`DonglePower`] in RAM; it applies at once and is
    /// saved by [`RpcRequest::SaveConfig`].
    SetDonglePower(DonglePower),
}

impl RpcRequest {
    /// Largest `postcard` encoding of a request, in bytes
    /// ([`RpcRequest::SetDisplay`] with every name at full length).
    pub const MAX_ENCODED_LEN: usize = 1 + DisplaySettings::MAX_ENCODED_LEN;
}

/// Why the keyboard rejected an [`RpcRequest`].
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum RpcError {
    /// `0`: layer index out of range.
    InvalidLayer,
    /// `1`: key position out of range.
    InvalidKeyIndex,
    /// `2`: hold-tap profile id out of range.
    InvalidProfileId,
    /// `3`: combo id out of range.
    InvalidComboId,
    /// `4`: a field value is not acceptable.
    InvalidParameter,
    /// `5`: reading or writing persistent storage failed.
    StorageError,
    /// `6`: the request could not be reassembled or decoded, or the response
    /// could not be encoded.
    CodecError,
    /// `7`: the request is valid but not supported by this firmware.
    Unsupported,
    /// `8`: the addressed board is not connected.
    NotConnected,
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidLayer => "invalid layer",
            Self::InvalidKeyIndex => "invalid key index",
            Self::InvalidProfileId => "invalid hold-tap profile id",
            Self::InvalidComboId => "invalid combo id",
            Self::InvalidParameter => "invalid parameter",
            Self::StorageError => "storage error",
            Self::CodecError => "codec error",
            Self::Unsupported => "unsupported request",
            Self::NotConnected => "component not connected",
        })
    }
}

impl core::error::Error for RpcError {}

/// A response from the keyboard to the configurator.
///
/// [`RpcResponse::Layer`] is far larger in memory than the other variants.
/// The crate is allocation-free, so it cannot be boxed; build responses in
/// place rather than moving them around.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[allow(clippy::large_enum_variant)]
pub enum RpcResponse {
    /// `0`: answer to [`RpcRequest::Ping`], echoing its value.
    Pong(u32),
    /// `1`: the request succeeded and has no data to return.
    Ok,
    /// `2`: answer to [`RpcRequest::GetDeviceInfo`].
    DeviceInfo(DeviceInfo),
    /// `3`: answer to [`RpcRequest::GetStatus`].
    Status(LiveStatus),
    /// `4`: answer to [`RpcRequest::GetLayer`].
    Layer {
        /// Layer index.
        layer: u8,
        /// One action per key position.
        keys: LayerKeys,
    },
    /// `5`: answer to [`RpcRequest::GetHoldTapProfile`].
    HoldTapProfile(HoldTapProfile),
    /// `6`: answer to [`RpcRequest::GetCombo`].
    Combo(ComboDef),
    /// `7`: answer to [`RpcRequest::GetPowerPolicy`].
    PowerPolicy(PowerPolicy),
    /// `8`: the request failed.
    Error(RpcError),
    /// `9`: answer to [`RpcRequest::GetDiagnostics`].
    Diagnostics(LinkDiagnostics),
    /// `10`: answer to [`RpcRequest::GetReconnectDiagnostics`].
    ReconnectDiagnostics(ReconnectDiagnostics),
    /// `11`: answer to [`RpcRequest::GetStatusWithBattery`].
    StatusWithBattery {
        /// The unchanged v1 status.
        status: LiveStatus,
        /// Last left voltage, or zero if unavailable.
        central_battery_mv: u16,
        /// Last right voltage, or zero if unavailable.
        peripheral_battery_mv: u16,
    },
    /// `12`: answer to [`RpcRequest::GetComponents`].
    Components(Components),
    /// `13`: answer to [`RpcRequest::GetDisplay`].
    Display {
        /// Screen designs the firmware has; 0 without a screen.
        screens: u8,
        /// The settings in RAM.
        settings: DisplaySettings,
    },
    /// `14`: answer to [`RpcRequest::GetDonglePower`].
    DonglePower(DonglePower),
}

impl From<RpcError> for RpcResponse {
    fn from(error: RpcError) -> Self {
        Self::Error(error)
    }
}

impl From<Result<(), RpcError>> for RpcResponse {
    fn from(result: Result<(), RpcError>) -> Self {
        match result {
            Ok(()) => Self::Ok,
            Err(error) => Self::Error(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::string::ToString;

    #[test]
    fn errors_convert_into_responses() {
        assert_eq!(
            RpcResponse::from(RpcError::InvalidLayer),
            RpcResponse::Error(RpcError::InvalidLayer)
        );
        assert_eq!(RpcResponse::from(Ok(())), RpcResponse::Ok);
        assert_eq!(
            RpcResponse::from(Err(RpcError::StorageError)),
            RpcResponse::Error(RpcError::StorageError)
        );
    }

    #[test]
    fn errors_display_as_text() {
        assert_eq!(RpcError::InvalidKeyIndex.to_string(), "invalid key index");
        assert_eq!(RpcError::Unsupported.to_string(), "unsupported request");
    }
}
