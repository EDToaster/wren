//! Values saved next to a bond, such as what its host subscribed to.
//!
//! A note names the bond it was written for, by a checksum of that bond as
//! stored. Bond and notes are separate writes, so a power cut can leave a
//! note from an earlier bond in the same slot, or a new bond with no notes
//! yet. Either way, a note read back only counts for the bond it names, and
//! the order of the writes no longer matters.

use serde::{Deserialize, Serialize};

/// A value that belongs to one bond.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct BondNote<T> {
    bond: u32,
    value: T,
}

impl<T> BondNote<T> {
    /// `value`, for the bond stored as `bond`.
    pub fn new(bond: &[u8], value: T) -> Self {
        Self {
            bond: crc32(bond),
            value,
        }
    }

    /// The value, if the note was written for the bond stored as `bond`.
    pub fn value_for(self, bond: &[u8]) -> Option<T> {
        (self.bond == crc32(bond)).then_some(self.value)
    }
}

/// CRC-32 (IEEE 802.3, reflected, init and xorout `0xFFFFFFFF`).
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &[u8] = b"old computer's bond";
    const NEW: &[u8] = b"new computer's bond";

    #[test]
    fn a_note_counts_only_for_its_own_bond() {
        let note = BondNote::new(OLD, 0b101u8);
        assert_eq!(note.value_for(OLD), Some(0b101));
        assert_eq!(note.value_for(NEW), None);
    }

    #[test]
    fn the_checksum_is_crc32() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }
}
