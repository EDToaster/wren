//! The Bluetooth profile that gets the keys, as the coordinator hands it to
//! the host links.

use wren_protocol::MAX_BT_PROFILES;

/// The active profile, with a count of the switches away from each profile.
///
/// The host links only see the latest choice and can miss the switches in
/// between, such as a switch away and back within one batch of keys.
/// Comparing counts with [`ProfileChoice::left_since`] still tells them every
/// host that is owed an all-keys-up report.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct ProfileChoice {
    slot: u8,
    /// Wrapping count of switches away from each profile.
    left: [u8; MAX_BT_PROFILES],
}

impl ProfileChoice {
    /// Profile 0, with no switches yet.
    pub const START: Self = Self {
        slot: 0,
        left: [0; MAX_BT_PROFILES],
    };

    /// The active profile.
    pub const fn slot(&self) -> u8 {
        self.slot
    }

    /// Makes `slot` the active profile. Returns `false` if it already was
    /// or does not exist.
    pub fn select(&mut self, slot: u8) -> bool {
        if slot == self.slot || usize::from(slot) >= MAX_BT_PROFILES {
            return false;
        }
        let left = &mut self.left[usize::from(self.slot)];
        *left = left.wrapping_add(1);
        self.slot = slot;
        true
    }

    /// The profiles switched away from between `seen` and `self`, bit `n`
    /// for profile `n`: each owes its host all keys up.
    pub fn left_since(&self, seen: &Self) -> u8 {
        (0..)
            .zip(self.left.iter().zip(seen.left))
            .filter(|(_, (now, then))| **now != *then)
            .fold(0, |mask, (slot, _)| mask | 1 << slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_owes_the_profile_left() {
        let seen = ProfileChoice::START;
        let mut now = seen;
        assert!(now.select(1));
        assert_eq!(now.left_since(&seen), 0b01);
        assert_eq!(now.left_since(&now), 0);
    }

    #[test]
    fn a_switch_away_and_back_seen_only_at_the_end_still_owes_a_release() {
        let seen = ProfileChoice::START;
        let mut now = seen;
        now.select(1);
        now.select(0);
        assert_eq!(now.slot(), seen.slot());
        assert_eq!(now.left_since(&seen), 0b11);
    }

    #[test]
    fn selecting_the_active_or_a_missing_profile_changes_nothing() {
        let mut now = ProfileChoice::START;
        assert!(!now.select(0));
        assert!(!now.select(MAX_BT_PROFILES as u8));
        assert_eq!(now, ProfileChoice::START);
    }
}
