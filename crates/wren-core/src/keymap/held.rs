//! What every key position is holding, with bit sets of the positions that
//! hold anything, so the engine only visits those.

use wren_protocol::MAX_KEYS;

use super::{Held, SLOT_COUNT};

const _: () = assert!(SLOT_COUNT <= u128::BITS as usize);

/// Bit `i` set for every position `i` in `0..SLOT_COUNT`.
const ALL: u128 = u128::MAX >> (u128::BITS as usize - SLOT_COUNT);

/// Bit `i` set for every physical position `i` in `0..MAX_KEYS`.
const PHYSICAL: u128 = u64::MAX as u128 >> (u64::BITS as usize - MAX_KEYS);

/// What each position holds. Every write goes through [`HeldSlots::set`],
/// which keeps the bit sets in step with the slots.
#[derive(Clone, Debug)]
pub(super) struct HeldSlots {
    slots: [Held; SLOT_COUNT],
    /// Bit `i` set: `slots[i]` is a [`Held::Key`].
    keys: u128,
    /// Bit `i` set: `slots[i]` is a [`Held::Layer`].
    layers: u128,
}

impl HeldSlots {
    pub(super) const EMPTY: Self = Self {
        slots: [Held::Nothing; SLOT_COUNT],
        keys: 0,
        layers: 0,
    };

    /// What `position` holds, or `None` past the last position.
    pub(super) fn get(&self, position: usize) -> Option<Held> {
        self.slots.get(position).copied()
    }

    /// Makes `position` hold `held`; past the last position it does nothing.
    #[inline(never)]
    pub(super) fn set(&mut self, position: usize, held: Held) {
        let Some(slot) = self.slots.get_mut(position) else {
            return;
        };
        *slot = held;
        let bit = 1 << position;
        self.keys &= !bit;
        self.layers &= !bit;
        match held {
            Held::Nothing => {}
            Held::Key { .. } => self.keys |= bit,
            Held::Layer(_) => self.layers |= bit,
        }
    }

    /// Empties `position` and returns what it held, or `None` past the last
    /// position.
    pub(super) fn take(&mut self, position: usize) -> Option<Held> {
        let held = self.get(position)?;
        self.set(position, Held::Nothing);
        Some(held)
    }

    /// Empties every position.
    pub(super) fn clear(&mut self) {
        *self = Self::EMPTY;
    }

    /// The first [`MAX_KEYS`] slots, the physical
    /// positions.
    pub(super) fn physical(&self) -> &[Held] {
        &self.slots[..MAX_KEYS]
    }

    /// Positions holding a key or modifier.
    pub(super) const fn key_positions(&self) -> u128 {
        self.keys
    }

    /// Physical positions holding a key or modifier.
    pub(super) const fn physical_key_positions(&self) -> u64 {
        // Physical positions are the lowest `MAX_KEYS` bits, at most 64.
        (self.keys & PHYSICAL) as u64
    }

    /// Positions holding a layer.
    pub(super) const fn layer_positions(&self) -> u128 {
        self.layers
    }

    /// Every position that holds a key or modifier, lowest first, with its
    /// code, modifiers and press order.
    pub(super) fn keys(&self) -> impl Iterator<Item = (usize, Held)> + '_ {
        self.in_set(self.keys)
    }

    /// Every position that holds a layer, lowest first, with the layer.
    pub(super) fn layers(&self) -> impl Iterator<Item = (usize, u8)> + '_ {
        self.in_set(self.layers)
            .filter_map(|(position, held)| match held {
                Held::Layer(layer) => Some((position, layer)),
                _ => None,
            })
    }

    /// Every position in `set` with what it holds, lowest first.
    pub(super) fn in_set(&self, set: u128) -> impl Iterator<Item = (usize, Held)> + '_ {
        bits(set & ALL).map(|position| (position, self.slots[position]))
    }
}

/// The positions of the bits set in `set`, lowest first.
pub(super) const fn bits(set: u128) -> Bits {
    Bits(set)
}

/// Iterator of [`bits`].
#[derive(Clone, Copy, Debug)]
pub(super) struct Bits(u128);

impl Iterator for Bits {
    type Item = usize;

    #[inline]
    fn next(&mut self) -> Option<usize> {
        if self.0 == 0 {
            return None;
        }
        let position = self.0.trailing_zeros() as usize;
        self.0 &= self.0 - 1;
        Some(position)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.0.count_ones() as usize;
        (len, Some(len))
    }
}
