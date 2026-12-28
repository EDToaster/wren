//! PDUs exchanged between the two halves over the Wren Split Service.
//!
//! Split PDUs are small enough to fit in a single GATT packet, so they are
//! sent as bare `postcard` bytes without the chunk header used for RPC.

use serde::{Deserialize, Serialize};

/// One debounced matrix edge packed inside [`SplitPeripheralEvent::KeyBatch`].
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct SplitKeyEdge {
    /// Bits 0..=2: row; bits 3..=5: column; bit 7: pressed. Bit 6 is reserved.
    pub packed: u8,
}

impl SplitKeyEdge {
    /// Packs the low three bits of each coordinate and the new switch state.
    pub const fn new(row: u8, col: u8, pressed: bool) -> Self {
        Self {
            packed: (row & 7) | ((col & 7) << 3) | ((pressed as u8) << 7),
        }
    }

    /// Row on the sending half.
    pub const fn row(self) -> u8 {
        self.packed & 7
    }
    /// Column on the sending half.
    pub const fn col(self) -> u8 {
        (self.packed >> 3) & 7
    }
    /// Whether this transition closed the switch.
    pub const fn pressed(self) -> bool {
        self.packed & 0x80 != 0
    }

    /// This position's bit in a `KeyBatch` `pressed_mask`.
    pub const fn mask_bit(self) -> u32 {
        pressed_bit(self.row(), self.col())
    }
}

/// Bit `row * 6 + col` of a [`SplitPeripheralEvent::KeyBatch`]
/// `pressed_mask`, or `0` for a position outside the six-column half.
pub const fn pressed_bit(row: u8, col: u8) -> u32 {
    let index = row as u32 * 6 + col as u32;
    if col < 6 && index < 32 { 1 << index } else { 0 }
}

/// Peripheral to central, notified on
/// [`SPLIT_PERIPHERAL_TO_CENTRAL_UUID`](crate::uuid::SPLIT_PERIPHERAL_TO_CENTRAL_UUID).
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SplitPeripheralEvent {
    /// `0`: a debounced matrix position changed.
    KeyEvent {
        /// Matrix row on the peripheral half.
        row: u8,
        /// Matrix column on the peripheral half.
        col: u8,
        /// `true` on press, `false` on release.
        pressed: bool,
    },
    /// `1`: peripheral battery measurement.
    BatteryLevel {
        /// State of charge, `0..=100`.
        percent: u8,
        /// Measured battery voltage, in millivolts.
        millivolts: u16,
    },
    /// `2`: acknowledges [`SplitCentralCommand::EnterSleep`]; the peripheral
    /// is about to enter System OFF.
    SleepAck,
    /// `3`: answer to [`SplitCentralCommand::Ping`], echoing its value.
    Pong(u16),
    /// `4`: sequenced batch of debounced matrix transitions.
    KeyBatch {
        /// Wrapping sequence number for gap detection on the central.
        seq: u8,
        /// Every switch held on the sending half once `edges` have applied,
        /// bit `row * 6 + col` (see [`pressed_bit`]). Lets the central
        /// recover from a lost batch, including a lost final key-up.
        pressed_mask: u32,
        /// Up to eight edges, oldest first. An empty batch only confirms
        /// `pressed_mask`.
        edges: heapless::Vec<SplitKeyEdge, 8>,
    },
}

impl SplitPeripheralEvent {
    /// Largest `postcard` encoding of an event, in bytes: a full `KeyBatch`
    /// with any `u32` mask. A 24-bit mask, all a Corne half sends, takes 15.
    pub const MAX_ENCODED_LEN: usize = 16;
}

/// Most edges [`reconcile_key_batch`] can produce: every held key released,
/// the batch's own edges, and every key pressed.
pub const MAX_RECONCILED_EDGES: usize = 24 + 8 + 24;

/// Turns a received [`SplitPeripheralEvent::KeyBatch`] into the edges the
/// central should apply, given `held`, the keys of that half it has applied
/// so far (updated in place).
///
/// After a sequence gap the keys are first brought to the state before the
/// batch, which is `pressed_mask` with the batch's edges undone newest
/// first. The edges then apply in order, skipping any that would not change
/// a key, and anything that still differs from `pressed_mask` is fixed last,
/// releases before presses.
pub fn reconcile_key_batch(
    held: &mut u32,
    gap: bool,
    pressed_mask: u32,
    edges: &[SplitKeyEdge],
) -> heapless::Vec<SplitKeyEdge, MAX_RECONCILED_EDGES> {
    let mut out = heapless::Vec::new();
    let pressed_mask = pressed_mask & HALF_MASK;
    if gap {
        let mut before = pressed_mask;
        for edge in edges.iter().rev() {
            if edge.pressed() {
                before &= !edge.mask_bit();
            } else {
                before |= edge.mask_bit();
            }
        }
        converge(held, before, &mut out);
    }
    for edge in edges {
        let bit = edge.mask_bit();
        if bit != 0 && (*held & bit != 0) != edge.pressed() {
            *held ^= bit;
            let _ = out.push(*edge);
        }
    }
    converge(held, pressed_mask, &mut out);
    out
}

/// The edges [`reconcile_key_batch`] returned, cut into batches of up to
/// eight to hand on. There is always at least one: its `pressed_mask` tells
/// which keys are up even when no key changed, as when a half comes back
/// holding nothing.
pub fn key_batches(edges: &[SplitKeyEdge]) -> impl Iterator<Item = &[SplitKeyEdge]> {
    edges.chunks(8).chain(edges.is_empty().then_some(edges))
}

/// Every position of a four-row, six-column half.
const HALF_MASK: u32 = 0x00FF_FFFF;

fn converge(
    held: &mut u32,
    target: u32,
    out: &mut heapless::Vec<SplitKeyEdge, MAX_RECONCILED_EDGES>,
) {
    for pressed in [false, true] {
        let mut diff = (*held ^ target) & if pressed { target } else { *held };
        while diff != 0 {
            let index = diff.trailing_zeros() as u8;
            diff &= diff - 1;
            let _ = out.push(SplitKeyEdge::new(index / 6, index % 6, pressed));
        }
    }
    *held = target;
}

/// Central to peripheral, written to
/// [`SPLIT_CENTRAL_TO_PERIPHERAL_UUID`](crate::uuid::SPLIT_CENTRAL_TO_PERIPHERAL_UUID).
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SplitCentralCommand {
    /// `0`: enter coordinated deep sleep after sending
    /// [`SplitPeripheralEvent::SleepAck`].
    EnterSleep,
    /// `1`: set the peripheral's split link TX power, in dBm.
    SetTxPower(i8),
    /// `2`: set the peripheral's matrix debounce times.
    SetDebounce {
        /// Debounce time for key presses, in milliseconds.
        press_ms: u8,
        /// Debounce time for key releases, in milliseconds.
        release_ms: u8,
    },
    /// `3`: set the peripheral's battery report interval, in seconds.
    SetBatteryInterval(u16),
    /// `4`: liveness check; answered by [`SplitPeripheralEvent::Pong`].
    Ping(u16),
    /// `5`: close the link and reboot into the UF2 bootloader.
    EnterBootloader,
}

impl SplitCentralCommand {
    /// Largest `postcard` encoding of a command, in bytes.
    pub const MAX_ENCODED_LEN: usize = 4;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn max_encoded_lens_cover_the_worst_cases() {
        let mut buf = [0u8; 16];
        let events = [
            SplitPeripheralEvent::KeyEvent {
                row: u8::MAX,
                col: u8::MAX,
                pressed: true,
            },
            SplitPeripheralEvent::BatteryLevel {
                percent: u8::MAX,
                millivolts: u16::MAX,
            },
            SplitPeripheralEvent::SleepAck,
            SplitPeripheralEvent::Pong(u16::MAX),
            SplitPeripheralEvent::KeyBatch {
                seq: 255,
                pressed_mask: u32::MAX,
                edges: heapless::Vec::from_slice(&[SplitKeyEdge::new(7, 7, true); 8]).unwrap(),
            },
        ];
        let longest = events
            .iter()
            .map(|event| postcard::to_slice(event, &mut buf).unwrap().len())
            .max();
        assert_eq!(longest, Some(SplitPeripheralEvent::MAX_ENCODED_LEN));

        let commands = [
            SplitCentralCommand::EnterSleep,
            SplitCentralCommand::SetTxPower(i8::MIN),
            SplitCentralCommand::SetDebounce {
                press_ms: u8::MAX,
                release_ms: u8::MAX,
            },
            SplitCentralCommand::SetBatteryInterval(u16::MAX),
            SplitCentralCommand::Ping(u16::MAX),
            SplitCentralCommand::EnterBootloader,
        ];
        let longest = commands
            .iter()
            .map(|command| postcard::to_slice(command, &mut buf).unwrap().len())
            .max();
        assert_eq!(longest, Some(SplitCentralCommand::MAX_ENCODED_LEN));
    }

    #[test]
    fn a_full_corne_batch_fits_one_default_mtu_notification() {
        let mut buf = [0u8; 32];
        let event = SplitPeripheralEvent::KeyBatch {
            seq: 255,
            pressed_mask: 0x00FF_FFFF,
            edges: heapless::Vec::from_slice(&[SplitKeyEdge::new(3, 5, true); 8]).unwrap(),
        };
        // ATT_MTU 23 leaves 20 bytes for a notification's value.
        assert_eq!(postcard::to_slice(&event, &mut buf).unwrap().len(), 15);
    }

    #[test]
    fn mask_bits_cover_the_half_and_nothing_else() {
        let mut all = 0;
        for row in 0..4 {
            for col in 0..6 {
                let bit = SplitKeyEdge::new(row, col, true).mask_bit();
                assert_eq!(bit.count_ones(), 1);
                assert_eq!(all & bit, 0);
                all |= bit;
            }
        }
        assert_eq!(all, 0x00FF_FFFF);
        assert_eq!(pressed_bit(0, 6), 0);
        assert_eq!(pressed_bit(7, 7), 0);
    }

    fn edges(list: &[(u8, u8, bool)]) -> heapless::Vec<SplitKeyEdge, 8> {
        list.iter()
            .map(|&(row, col, pressed)| SplitKeyEdge::new(row, col, pressed))
            .collect()
    }

    #[test]
    fn in_sequence_batches_replay_edges_in_order_and_skip_duplicates() {
        let mut held = 0;
        let batch = edges(&[(0, 0, true), (0, 1, true), (0, 0, false)]);
        let out = reconcile_key_batch(&mut held, false, pressed_bit(0, 1), &batch);
        assert_eq!(out.as_slice(), batch.as_slice());
        // A resent press of a held key changes nothing.
        let again = edges(&[(0, 1, true)]);
        assert!(reconcile_key_batch(&mut held, false, pressed_bit(0, 1), &again).is_empty());
        assert_eq!(held, pressed_bit(0, 1));
    }

    #[test]
    fn a_gap_releases_a_stuck_key_before_replaying_the_batch() {
        // The batch releasing (1, 1) was lost; the next one presses (2, 2).
        let mut held = pressed_bit(1, 1);
        let batch = edges(&[(2, 2, true)]);
        let out = reconcile_key_batch(&mut held, true, pressed_bit(2, 2), &batch);
        assert_eq!(
            out.as_slice(),
            edges(&[(1, 1, false), (2, 2, true)]).as_slice()
        );
        assert_eq!(held, pressed_bit(2, 2));
    }

    #[test]
    fn a_gap_presses_a_missed_held_key_before_the_batch() {
        // The press of (3, 0) was lost and it is still held.
        let mut held = 0;
        let batch = edges(&[(0, 4, true), (0, 4, false)]);
        let out = reconcile_key_batch(&mut held, true, pressed_bit(3, 0), &batch);
        assert_eq!(
            out.as_slice(),
            edges(&[(3, 0, true), (0, 4, true), (0, 4, false)]).as_slice()
        );
        assert_eq!(held, pressed_bit(3, 0));
    }

    #[test]
    fn an_empty_confirmation_releases_keys_whose_release_was_lost() {
        let mut held = pressed_bit(0, 0) | pressed_bit(3, 5);
        let out = reconcile_key_batch(&mut held, true, 0, &[]);
        assert_eq!(
            out.as_slice(),
            edges(&[(0, 0, false), (3, 5, false)]).as_slice()
        );
        assert_eq!(held, 0);
        // Seen in sequence after the real release, it changes nothing.
        assert!(reconcile_key_batch(&mut held, false, 0, &[]).is_empty());
    }

    #[test]
    fn a_half_back_with_nothing_held_still_makes_a_batch() {
        let mut held = 0;
        let out = reconcile_key_batch(&mut held, false, 0, &[]);
        assert!(out.is_empty());
        assert_eq!(key_batches(&out).collect::<std::vec::Vec<_>>(), [&[][..]]);
    }

    #[test]
    fn edges_are_cut_into_batches_of_eight() {
        let mut held = 0;
        let out = reconcile_key_batch(&mut held, false, 0x3FF, &[]);
        let sizes: std::vec::Vec<_> = key_batches(&out).map(<[_]>::len).collect();
        assert_eq!(sizes, [8, 2]);
    }

    #[test]
    fn a_mask_disagreeing_with_in_sequence_edges_wins() {
        let mut held = 0;
        let batch = edges(&[(0, 0, true)]);
        let mask = pressed_bit(0, 0) | pressed_bit(1, 2);
        let out = reconcile_key_batch(&mut held, false, mask, &batch);
        assert_eq!(
            out.as_slice(),
            edges(&[(0, 0, true), (1, 2, true)]).as_slice()
        );
        assert_eq!(held, mask);
    }

    #[test]
    fn packed_matrix_coordinates_round_trip_without_setting_reserved_bit() {
        for row in 0..8 {
            for col in 0..8 {
                for pressed in [false, true] {
                    let edge = SplitKeyEdge::new(row, col, pressed);
                    assert_eq!(
                        (edge.row(), edge.col(), edge.pressed()),
                        (row, col, pressed)
                    );
                    assert_eq!(edge.packed & 0x40, 0);
                }
            }
        }
    }
}
