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
        /// Up to eight edges, oldest first; the complete PDU is at most 11 bytes.
        edges: heapless::Vec<SplitKeyEdge, 8>,
    },
}

impl SplitPeripheralEvent {
    /// Largest `postcard` encoding of an event, in bytes.
    pub const MAX_ENCODED_LEN: usize = 11;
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
        ];
        let longest = commands
            .iter()
            .map(|command| postcard::to_slice(command, &mut buf).unwrap().len())
            .max();
        assert_eq!(longest, Some(SplitCentralCommand::MAX_ENCODED_LEN));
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
