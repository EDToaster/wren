//! BLE GATT UUIDs for the Wren config and split services.
//!
//! All Wren UUIDs share the 128-bit base
//! `5752454e-XXXX-4000-8000-00805f9b34fb` (`5752454E` is ASCII `"WREN"`) and
//! differ only in the 16-bit `XXXX` field.
//!
//! Each UUID is a [`Uuid128`] exposing three representations:
//!
//! - [`Uuid128::as_str`]: canonical lowercase text, as used by WebBluetooth and
//!   by string-literal attributes such as `trouble-host`'s
//!   `#[gatt_service(uuid = "...")]`.
//! - [`Uuid128::to_le_bytes`]: little-endian bytes, the over-the-air order used
//!   in advertising data and by `trouble_host::prelude::Uuid::new_long`.
//! - [`Uuid128::to_be_bytes`]: big-endian bytes, matching the reading order of
//!   the canonical text.

/// The Wren base UUID with a zeroed 16-bit identifier field.
pub const WREN_UUID_BASE: u128 = 0x5752454e_0000_4000_8000_00805f9b34fb;

/// Bit offset of the 16-bit identifier field inside the 128-bit UUID.
const SHORT_ID_SHIFT: u32 = 80;

/// A 128-bit Wren BLE UUID with its canonical text form.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Uuid128 {
    canonical: &'static str,
    value: u128,
}

impl Uuid128 {
    /// Builds a UUID from its canonical lowercase text
    /// (`xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`).
    ///
    /// # Panics
    ///
    /// Panics if `canonical` is not a canonical lowercase UUID. All UUIDs in
    /// this module are constants, so a malformed one fails the build.
    pub const fn from_canonical(canonical: &'static str) -> Self {
        Self {
            canonical,
            value: parse_canonical(canonical),
        }
    }

    /// Canonical lowercase text form.
    pub const fn as_str(&self) -> &'static str {
        self.canonical
    }

    /// The UUID as a 128-bit integer (`0x5752454e_...`).
    pub const fn as_u128(&self) -> u128 {
        self.value
    }

    /// Big-endian bytes: the canonical text read left to right.
    pub const fn to_be_bytes(&self) -> [u8; 16] {
        self.value.to_be_bytes()
    }

    /// Little-endian bytes: the order BLE puts on the air and the order
    /// `trouble-host` expects for 128-bit UUIDs.
    pub const fn to_le_bytes(&self) -> [u8; 16] {
        self.value.to_le_bytes()
    }

    /// The 16-bit identifier field (`XXXX` in the base UUID).
    pub const fn short_id(&self) -> u16 {
        (self.value >> SHORT_ID_SHIFT) as u16
    }
}

/// Returns the 128-bit value of the Wren UUID with identifier field `short_id`.
pub const fn wren_uuid_u128(short_id: u16) -> u128 {
    WREN_UUID_BASE | ((short_id as u128) << SHORT_ID_SHIFT)
}

/// Returns the big-endian bytes of the Wren UUID with identifier `short_id`.
pub const fn wren_uuid_be_bytes(short_id: u16) -> [u8; 16] {
    wren_uuid_u128(short_id).to_be_bytes()
}

/// Returns the little-endian bytes of the Wren UUID with identifier `short_id`.
pub const fn wren_uuid_le_bytes(short_id: u16) -> [u8; 16] {
    wren_uuid_u128(short_id).to_le_bytes()
}

const fn hex_value(digit: u8) -> u128 {
    match digit {
        b'0'..=b'9' => (digit - b'0') as u128,
        b'a'..=b'f' => (digit - b'a' + 10) as u128,
        _ => panic!("UUID must use lowercase hexadecimal digits"),
    }
}

const fn parse_canonical(text: &str) -> u128 {
    let bytes = text.as_bytes();
    assert!(bytes.len() == 36, "canonical UUID text is 36 characters");
    let mut value = 0u128;
    let mut i = 0;
    while i < bytes.len() {
        if matches!(i, 8 | 13 | 18 | 23) {
            assert!(bytes[i] == b'-', "canonical UUID groups are 8-4-4-4-12");
        } else {
            value = (value << 4) | hex_value(bytes[i]);
        }
        i += 1;
    }
    value
}

/// Declares a Wren UUID: the [`Uuid128`] itself plus flat `_STR`, `_BE` and
/// `_LE` constants, and checks at compile time that the text matches the base
/// UUID and the documented 16-bit identifier.
macro_rules! wren_uuids {
    ($(
        $(#[$doc:meta])*
        $name:ident, $str_name:ident, $be_name:ident, $le_name:ident = $short:literal, $text:literal;
    )*) => {
        $(
            $(#[$doc])*
            pub const $name: Uuid128 = Uuid128::from_canonical($text);

            #[doc = concat!("Canonical text of [`", stringify!($name), "`].")]
            pub const $str_name: &str = $text;

            #[doc = concat!("Big-endian bytes of [`", stringify!($name), "`].")]
            pub const $be_name: [u8; 16] = $name.to_be_bytes();

            #[doc = concat!("Little-endian bytes of [`", stringify!($name), "`], as expected by `trouble-host`.")]
            pub const $le_name: [u8; 16] = $name.to_le_bytes();

            const _: () = assert!($name.as_u128() == wren_uuid_u128($short));
        )*

        /// Every Wren UUID, in `docs/protocol.md` table order.
        pub const ALL_UUIDS: &[Uuid128] = &[$($name),*];
    };
}

wren_uuids! {
    /// Wren Config Service: primary service exposed to the host.
    CONFIG_SERVICE_UUID, CONFIG_SERVICE_UUID_STR, CONFIG_SERVICE_UUID_BE, CONFIG_SERVICE_UUID_LE
        = 0x0001, "5752454e-0001-4000-8000-00805f9b34fb";

    /// Config RPC RX characteristic: Write / Write Without Response
    /// (host to keyboard).
    CONFIG_RPC_RX_UUID, CONFIG_RPC_RX_UUID_STR, CONFIG_RPC_RX_UUID_BE, CONFIG_RPC_RX_UUID_LE
        = 0x0002, "5752454e-0002-4000-8000-00805f9b34fb";

    /// Config RPC TX characteristic: Notify (keyboard to host).
    CONFIG_RPC_TX_UUID, CONFIG_RPC_TX_UUID_STR, CONFIG_RPC_TX_UUID_BE, CONFIG_RPC_TX_UUID_LE
        = 0x0003, "5752454e-0003-4000-8000-00805f9b34fb";

    /// Wren Split Service: primary service exposed by the peripheral half.
    SPLIT_SERVICE_UUID, SPLIT_SERVICE_UUID_STR, SPLIT_SERVICE_UUID_BE, SPLIT_SERVICE_UUID_LE
        = 0x0100, "5752454e-0100-4000-8000-00805f9b34fb";

    /// Split peripheral-to-central characteristic: Notify (key events,
    /// battery, sleep ack).
    SPLIT_PERIPHERAL_TO_CENTRAL_UUID, SPLIT_PERIPHERAL_TO_CENTRAL_UUID_STR,
    SPLIT_PERIPHERAL_TO_CENTRAL_UUID_BE, SPLIT_PERIPHERAL_TO_CENTRAL_UUID_LE
        = 0x0101, "5752454e-0101-4000-8000-00805f9b34fb";

    /// Split central-to-peripheral characteristic: Write Without Response
    /// (sleep command, hints).
    SPLIT_CENTRAL_TO_PERIPHERAL_UUID, SPLIT_CENTRAL_TO_PERIPHERAL_UUID_STR,
    SPLIT_CENTRAL_TO_PERIPHERAL_UUID_BE, SPLIT_CENTRAL_TO_PERIPHERAL_UUID_LE
        = 0x0102, "5752454e-0102-4000-8000-00805f9b34fb";
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::format;
    use std::string::String;

    fn format_be(bytes: [u8; 16]) -> String {
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        format!(
            "{}-{}-{}-{}-{}",
            &hex[0..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..32]
        )
    }

    #[test]
    fn documented_uuid_table() {
        let table = [
            (CONFIG_SERVICE_UUID, "5752454e-0001-4000-8000-00805f9b34fb"),
            (CONFIG_RPC_RX_UUID, "5752454e-0002-4000-8000-00805f9b34fb"),
            (CONFIG_RPC_TX_UUID, "5752454e-0003-4000-8000-00805f9b34fb"),
            (SPLIT_SERVICE_UUID, "5752454e-0100-4000-8000-00805f9b34fb"),
            (
                SPLIT_PERIPHERAL_TO_CENTRAL_UUID,
                "5752454e-0101-4000-8000-00805f9b34fb",
            ),
            (
                SPLIT_CENTRAL_TO_PERIPHERAL_UUID,
                "5752454e-0102-4000-8000-00805f9b34fb",
            ),
        ];
        assert_eq!(ALL_UUIDS.len(), table.len());
        for ((uuid, text), listed) in table.iter().zip(ALL_UUIDS) {
            assert_eq!(uuid, listed);
            assert_eq!(uuid.as_str(), *text);
            assert_eq!(format_be(uuid.to_be_bytes()), *text);
        }
    }

    #[test]
    fn byte_orders_are_exact() {
        assert_eq!(
            CONFIG_SERVICE_UUID_BE,
            [
                0x57, 0x52, 0x45, 0x4e, 0x00, 0x01, 0x40, 0x00, 0x80, 0x00, 0x00, 0x80, 0x5f, 0x9b,
                0x34, 0xfb
            ]
        );
        assert_eq!(
            CONFIG_SERVICE_UUID_LE,
            [
                0xfb, 0x34, 0x9b, 0x5f, 0x80, 0x00, 0x00, 0x80, 0x00, 0x40, 0x01, 0x00, 0x4e, 0x45,
                0x52, 0x57
            ]
        );
        assert_eq!(
            SPLIT_CENTRAL_TO_PERIPHERAL_UUID_LE,
            [
                0xfb, 0x34, 0x9b, 0x5f, 0x80, 0x00, 0x00, 0x80, 0x00, 0x40, 0x02, 0x01, 0x4e, 0x45,
                0x52, 0x57
            ]
        );
        for uuid in ALL_UUIDS {
            let mut reversed = uuid.to_be_bytes();
            reversed.reverse();
            assert_eq!(uuid.to_le_bytes(), reversed);
        }
    }

    #[test]
    fn base_spells_wren_and_short_ids_round_trip() {
        assert_eq!(&CONFIG_SERVICE_UUID_BE[..4], b"WREN");
        let short_ids: std::vec::Vec<u16> = ALL_UUIDS.iter().map(Uuid128::short_id).collect();
        assert_eq!(short_ids, [0x0001, 0x0002, 0x0003, 0x0100, 0x0101, 0x0102]);
        for uuid in ALL_UUIDS {
            assert_eq!(wren_uuid_u128(uuid.short_id()), uuid.as_u128());
            assert_eq!(wren_uuid_be_bytes(uuid.short_id()), uuid.to_be_bytes());
            assert_eq!(wren_uuid_le_bytes(uuid.short_id()), uuid.to_le_bytes());
        }
    }
}
