//! Saved settings of the dongle's screen.

use heapless::String;
use serde::{Deserialize, Serialize};

/// Longest host name, in bytes.
pub const HOST_NAME_LEN: usize = 10;
/// Longest layer name, in bytes.
pub const LAYER_NAME_LEN: usize = 6;
/// Places for computers: USB, then the Bluetooth profiles.
pub const HOST_PLACES: usize = 1 + crate::MAX_BT_PROFILES;

/// What the dongle's screen shows and how.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct DisplaySettings {
    /// Which screen design to show, an index below the firmware's screen
    /// count.
    pub screen: u8,
    /// Backlight in percent, `1..=100`.
    pub brightness_pct: u8,
    /// Idle minutes until the backlight turns off; 0 keeps it on.
    pub off_after_min: u8,
    /// Name of each computer: USB first, then Bluetooth profiles 0 to 3.
    /// Printable ASCII; empty shows a default.
    pub host_names: [String<HOST_NAME_LEN>; HOST_PLACES],
    /// Name of each layer. Printable ASCII; empty shows the layer number.
    pub layer_names: [String<LAYER_NAME_LEN>; crate::MAX_LAYERS],
}

impl Default for DisplaySettings {
    /// Screen 1 at 100 %, never turning off, Bluetooth profiles 0 and 1
    /// named DESK and MAC, and the layers of the factory keymap named Base,
    /// Nav, Num and Sys.
    fn default() -> Self {
        let mut host_names: [String<HOST_NAME_LEN>; HOST_PLACES] = Default::default();
        for (name, default) in host_names.iter_mut().zip(["", "DESK", "MAC"]) {
            let _ = name.push_str(default);
        }
        let mut layer_names: [String<LAYER_NAME_LEN>; crate::MAX_LAYERS] = Default::default();
        for (name, default) in layer_names.iter_mut().zip(["Base", "Nav", "Num", "Sys"]) {
            let _ = name.push_str(default);
        }
        Self {
            screen: 1,
            brightness_pct: 100,
            off_after_min: 0,
            host_names,
            layer_names,
        }
    }
}

impl DisplaySettings {
    /// Largest `postcard` encoding, in bytes: three `u8` and every string at
    /// full length behind its one-byte length.
    pub const MAX_ENCODED_LEN: usize =
        3 + HOST_PLACES * (1 + HOST_NAME_LEN) + crate::MAX_LAYERS * (1 + LAYER_NAME_LEN);

    /// `true` if every name is printable ASCII (`0x20..=0x7E`).
    pub fn names_printable(&self) -> bool {
        let printable = |name: &str| name.bytes().all(|byte| (0x20..=0x7E).contains(&byte));
        self.host_names.iter().all(|name| printable(name))
            && self.layer_names.iter().all(|name| printable(name))
    }
}
