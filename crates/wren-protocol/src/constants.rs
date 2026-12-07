//! Protocol-wide constants and USB transport identifiers.
//!
//! Values mirror the "Constants & Transport Identifiers" table in
//! `docs/protocol.md`.

/// Wire protocol version, incremented on breaking schema changes.
pub const PROTOCOL_VERSION: u16 = 1;

/// Maximum key positions per layer. Corne uses 42 positions (`0..42`).
pub const MAX_KEYS: usize = 64;

/// Maximum number of layers. The default Corne layout defines 3 (`0..3`).
pub const MAX_LAYERS: usize = 8;

/// Maximum number of hold-tap profiles. The default Corne layout defines 2
/// (`0 = hml`, `1 = hmr`).
pub const MAX_HOLD_TAP_PROFILES: usize = 8;

/// Maximum number of combos.
pub const MAX_COMBOS: usize = 16;

/// Maximum trigger keys per combo.
pub const MAX_COMBO_KEYS: usize = 4;

/// Number of BLE host profiles (`0..4`).
pub const MAX_BT_PROFILES: usize = 4;

/// Largest reassembled `postcard` RPC message, in bytes.
pub const MAX_RPC_PAYLOAD: usize = 512;

/// USB vendor ID (pid.codes development VID).
pub const USB_VID: u16 = 0x1209;

/// USB product ID (ASCII `"WR"`).
pub const USB_PID: u16 = 0x5752;

/// Vendor usage page of the Raw HID RPC interface, used by WebHID filters.
pub const USB_RAW_HID_USAGE_PAGE: u16 = 0xFF60;

/// Vendor usage of the Raw HID RPC interface, used by WebHID filters.
pub const USB_RAW_HID_USAGE: u16 = 0x61;

/// Fixed Raw HID report size in bytes, for both IN and OUT reports.
pub const USB_RAW_HID_REPORT_SIZE: usize = 64;

/// `GPREGRET` value that makes the Adafruit nRF52 bootloader stay in UF2 mode
/// after the reset triggered by [`Action::Bootloader`](crate::Action::Bootloader)
/// or [`RpcRequest::EnterBootloader`](crate::RpcRequest::EnterBootloader).
pub const BOOTLOADER_GPREGRET_MAGIC: u8 = 0x57;

const _: () = {
    // `HoldTapProfile::hold_trigger_mask` is a `u64` with one bit per key.
    assert!(MAX_KEYS <= u64::BITS as usize);
    // `ComboDef::layer_mask` and `LiveStatus::active_layer_mask` are `u8`.
    assert!(MAX_LAYERS <= u8::BITS as usize);
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_match_protocol_doc() {
        assert_eq!(PROTOCOL_VERSION, 1);
        assert_eq!(MAX_KEYS, 64);
        assert_eq!(MAX_LAYERS, 8);
        assert_eq!(MAX_HOLD_TAP_PROFILES, 8);
        assert_eq!(MAX_COMBOS, 16);
        assert_eq!(MAX_COMBO_KEYS, 4);
        assert_eq!(MAX_BT_PROFILES, 4);
        assert_eq!(MAX_RPC_PAYLOAD, 512);
        assert_eq!(USB_VID, 0x1209);
        assert_eq!(USB_PID, 0x5752);
        assert_eq!(USB_PID.to_be_bytes(), *b"WR");
        assert_eq!(USB_RAW_HID_USAGE_PAGE, 0xFF60);
        assert_eq!(USB_RAW_HID_USAGE, 0x61);
        assert_eq!(USB_RAW_HID_REPORT_SIZE, 64);
        assert_eq!(BOOTLOADER_GPREGRET_MAGIC, 0x57);
    }
}
