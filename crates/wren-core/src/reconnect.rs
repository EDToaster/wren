//! Advertising and initial listening policy for bonded BLE hosts.
//!
//! High-duty directed advertising (up to 1.28 s, by spec) only reaches a
//! host whose controller accepts the advertisement's target address, and it
//! delays the undirected advertising behind it when it does not. The target
//! the controller puts in it depends on the bond:
//!
//! - Without the host's IRK, it is the host's identity address. A host that
//!   gave no IRK cannot be using private addresses the keyboard would know.
//! - With the IRK, the controller's resolving list turns it into a fresh
//!   resolvable private address of the host. A host that initiates from its
//!   own private addresses resolves it; a host that initiates from its
//!   public address may not, and is left to undirected advertising.
//!
//! So a bond with an IRK only gets directed advertising once the host's last
//! link showed that it uses private addresses.
//!
//! Addresses are in HCI order: `addr[5]` is the most significant byte.

/// HCI address types, as in an `LE Enhanced Connection Complete` event.
const RANDOM: u8 = 0x01;
const PUBLIC_IDENTITY: u8 = 0x02;
const RANDOM_IDENTITY: u8 = 0x03;

/// The two most significant bits of a random address.
fn random_subtype(addr: [u8; 6]) -> u8 {
    addr[5] >> 6
}

/// The peer of a link connected from a resolvable private address: one
/// the controller resolved to an identity, or one it passed on as is.
pub fn link_was_private(kind: u8, addr: [u8; 6]) -> bool {
    match kind {
        PUBLIC_IDENTITY | RANDOM_IDENTITY => true,
        RANDOM => random_subtype(addr) == 0b01,
        _ => false,
    }
}

/// A bonded host with identity address `addr` of HCI type `kind` (public
/// `0x00` or random `0x01`) can be reached by directed advertising.
/// `has_irk` says whether the bond holds its IRK, `last_link_private`
/// what [`link_was_private`] said of its last trusted link, if known.
pub fn direct_to(kind: u8, addr: [u8; 6], has_irk: bool, last_link_private: Option<bool>) -> bool {
    let identity = match kind {
        0x00 => true,
        // Only a static random address can be an identity.
        RANDOM => random_subtype(addr) == 0b11,
        _ => false,
    };
    identity && (!has_irk || last_link_private == Some(true))
}

/// Skip only the initial directed prefix on System OFF wake. Later profile
/// selections still use the usual directed advertising eligibility checks.
pub fn direct_first_burst(woke_from_off: bool, fast_reconnect: bool) -> bool {
    !(woke_from_off && fast_reconnect)
}

/// One local listening window per accepted link. Never override pairing.
/// An active host gets longer to finish encryption and set up HID.
pub fn listen_window_ms(bonded: bool, active: bool, fast_reconnect: bool) -> Option<u64> {
    if !fast_reconnect || !bonded {
        None
    } else if active {
        Some(3000)
    } else {
        Some(600)
    }
}

#[cfg(test)]
mod tests;
