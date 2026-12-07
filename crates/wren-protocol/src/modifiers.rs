//! [`Modifiers`]: the HID modifier bitmask.

use core::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, BitXor, BitXorAssign, Not};

use serde::{Deserialize, Serialize};

/// A set of modifier keys, in USB HID keyboard report bit order.
///
/// On the wire this is a single raw byte.
#[derive(
    Serialize, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default,
)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[serde(transparent)]
pub struct Modifiers(pub u8);

impl Modifiers {
    /// No modifiers.
    pub const NONE: Self = Self(0x00);
    /// Bit 0: Left Ctrl.
    pub const LCTRL: Self = Self(0x01);
    /// Bit 1: Left Shift.
    pub const LSHIFT: Self = Self(0x02);
    /// Bit 2: Left Alt.
    pub const LALT: Self = Self(0x04);
    /// Bit 3: Left Gui.
    pub const LGUI: Self = Self(0x08);
    /// Bit 4: Right Ctrl.
    pub const RCTRL: Self = Self(0x10);
    /// Bit 5: Right Shift.
    pub const RSHIFT: Self = Self(0x20);
    /// Bit 6: Right Alt.
    pub const RALT: Self = Self(0x40);
    /// Bit 7: Right Gui.
    pub const RGUI: Self = Self(0x80);
    /// Every modifier.
    pub const ALL: Self = Self(0xFF);

    /// Builds a set from its raw bits.
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits)
    }

    /// The raw bits, as placed in byte 0 of a keyboard HID report.
    pub const fn bits(&self) -> u8 {
        self.0
    }

    /// `true` if no modifier is set.
    pub const fn is_empty(&self) -> bool {
        self.0 == 0
    }

    /// `true` if every modifier in `other` is also in `self`.
    pub const fn contains(&self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// `true` if `self` and `other` share at least one modifier.
    pub const fn intersects(&self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    /// Modifiers in `self`, `other` or both. Usable in `const` contexts, where
    /// the `|` operator is not.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Modifiers in both `self` and `other`.
    #[must_use]
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// Modifiers in `self` that are not in `other`.
    #[must_use]
    pub const fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// Adds every modifier in `other`.
    pub const fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    /// Removes every modifier in `other`.
    pub const fn remove(&mut self, other: Self) {
        self.0 &= !other.0;
    }
}

impl From<u8> for Modifiers {
    fn from(bits: u8) -> Self {
        Self(bits)
    }
}

impl From<Modifiers> for u8 {
    fn from(mods: Modifiers) -> Self {
        mods.0
    }
}

impl BitOr for Modifiers {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        self.union(rhs)
    }
}

impl BitOrAssign for Modifiers {
    fn bitor_assign(&mut self, rhs: Self) {
        self.insert(rhs);
    }
}

impl BitAnd for Modifiers {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self {
        self.intersection(rhs)
    }
}

impl BitAndAssign for Modifiers {
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}

impl BitXor for Modifiers {
    type Output = Self;

    fn bitxor(self, rhs: Self) -> Self {
        Self(self.0 ^ rhs.0)
    }
}

impl BitXorAssign for Modifiers {
    fn bitxor_assign(&mut self, rhs: Self) {
        self.0 ^= rhs.0;
    }
}

impl Not for Modifiers {
    type Output = Self;

    fn not(self) -> Self {
        Self(!self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bit_values_match_protocol_doc() {
        assert_eq!(Modifiers::NONE.0, 0x00);
        assert_eq!(Modifiers::LCTRL.0, 0x01);
        assert_eq!(Modifiers::LSHIFT.0, 0x02);
        assert_eq!(Modifiers::LALT.0, 0x04);
        assert_eq!(Modifiers::LGUI.0, 0x08);
        assert_eq!(Modifiers::RCTRL.0, 0x10);
        assert_eq!(Modifiers::RSHIFT.0, 0x20);
        assert_eq!(Modifiers::RALT.0, 0x40);
        assert_eq!(Modifiers::RGUI.0, 0x80);
        assert_eq!(Modifiers::ALL.0, 0xFF);
        assert_eq!(Modifiers::default(), Modifiers::NONE);
    }

    #[test]
    fn set_queries() {
        const CTRL_SHIFT: Modifiers = Modifiers::LCTRL.union(Modifiers::LSHIFT);
        assert_eq!(CTRL_SHIFT.bits(), 0x03);
        assert!(CTRL_SHIFT.contains(Modifiers::LCTRL));
        assert!(CTRL_SHIFT.contains(CTRL_SHIFT));
        assert!(CTRL_SHIFT.contains(Modifiers::NONE));
        assert!(!CTRL_SHIFT.contains(Modifiers::LALT));
        assert!(!CTRL_SHIFT.contains(Modifiers::LCTRL.union(Modifiers::LALT)));
        assert!(CTRL_SHIFT.intersects(Modifiers::LCTRL.union(Modifiers::LALT)));
        assert!(!CTRL_SHIFT.intersects(Modifiers::RGUI));
        assert!(!CTRL_SHIFT.is_empty());
        assert!(Modifiers::NONE.is_empty());
        assert_eq!(
            CTRL_SHIFT.intersection(Modifiers::LSHIFT),
            Modifiers::LSHIFT
        );
        assert_eq!(CTRL_SHIFT.difference(Modifiers::LSHIFT), Modifiers::LCTRL);
    }

    #[test]
    fn operators_and_mutation() {
        let mut mods = Modifiers::LCTRL | Modifiers::RALT;
        assert_eq!(mods.0, 0x41);
        mods |= Modifiers::LGUI;
        assert_eq!(mods.0, 0x49);
        mods &= Modifiers::LCTRL | Modifiers::LGUI;
        assert_eq!(mods.0, 0x09);
        mods ^= Modifiers::LCTRL;
        assert_eq!(mods, Modifiers::LGUI);
        assert_eq!(mods ^ Modifiers::LGUI, Modifiers::NONE);
        assert_eq!(mods & Modifiers::LCTRL, Modifiers::NONE);
        assert_eq!(!Modifiers::NONE, Modifiers::ALL);

        mods.insert(Modifiers::RSHIFT);
        assert!(mods.contains(Modifiers::RSHIFT));
        mods.remove(Modifiers::LGUI | Modifiers::RSHIFT);
        assert!(mods.is_empty());

        assert_eq!(Modifiers::from(0x22), Modifiers::LSHIFT | Modifiers::RSHIFT);
        assert_eq!(u8::from(Modifiers::RGUI), 0x80);
        assert_eq!(Modifiers::from_bits(0x80), Modifiers::RGUI);
    }
}
