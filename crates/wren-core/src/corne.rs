//! The Corne (6-column, 42-key) board: matrix geometry and factory keymap.
//!
//! Key positions follow the ZMK `corne` shield transform, row-major across
//! both halves:
//!
//! ```text
//!   Left half                    Right half
//!  0  1  2  3  4  5          6  7  8  9 10 11
//! 12 13 14 15 16 17         18 19 20 21 22 23
//! 24 25 26 27 28 29         30 31 32 33 34 35
//!          36 37 38         39 40 41
//! ```
//!
//! The factory keymap started as `config/corne.keymap` of
//! `EDToaster/edtoaster-zmk-keymaps`. It adds a system layer, reached by
//! holding both layer keys, that holds `BtClear` and a bootloader key for the
//! dongle and each half.

use wren_protocol::{
    Action, Component, HoldTapFlavor, HoldTapProfile, KeyCode, MAX_KEYS, Modifiers, pressed_bit,
};

/// Which half of a split keyboard a matrix position belongs to.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SplitHalf {
    /// The left half (the split central on a dongleless Corne).
    Left,
    /// The right half (the split peripheral on a dongleless Corne).
    Right,
}

/// Maps a half-local matrix coordinate to a logical key position.
///
/// Each half is a 4 x 6 `col2row` matrix. Rows 0 to 2 use all six columns.
/// Row 3 is the thumb cluster and only has three keys: local columns 3, 4, 5
/// on the left half and local columns 0, 1, 2 on the right half. Right half
/// local column `c` is logical column `6 + c`, so column 0 is the innermost
/// column on that half.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct CorneMatrixMap;

impl CorneMatrixMap {
    /// Matrix rows per half.
    pub const ROWS: usize = 4;

    /// Matrix columns per half.
    pub const COLS: usize = 6;

    /// Logical key positions across both halves.
    pub const KEY_COUNT: u8 = 42;

    /// Row index of the thumb cluster.
    pub const THUMB_ROW: u8 = 3;

    /// Thumb keys per half.
    pub const THUMBS_PER_HALF: u8 = 3;

    /// Logical position of the first thumb key (left half, local column 3).
    const FIRST_THUMB: u8 = 36;

    /// Logical key position (`0..42`) of a half-local matrix coordinate, or
    /// `None` if the matrix has no key there.
    pub const fn key_index(half: SplitHalf, row: u8, col: u8) -> Option<u8> {
        if row as usize >= Self::ROWS || col as usize >= Self::COLS {
            return None;
        }
        let cols = Self::COLS as u8;
        if row < Self::THUMB_ROW {
            let base = row * 2 * cols;
            return Some(match half {
                SplitHalf::Left => base + col,
                SplitHalf::Right => base + cols + col,
            });
        }
        match half {
            // Left thumbs sit under the three innermost columns: 3, 4, 5.
            SplitHalf::Left if col >= cols - Self::THUMBS_PER_HALF => {
                Some(Self::FIRST_THUMB + col - (cols - Self::THUMBS_PER_HALF))
            }
            // Right thumbs sit under the three innermost columns: 0, 1, 2.
            SplitHalf::Right if col < Self::THUMBS_PER_HALF => {
                Some(Self::FIRST_THUMB + Self::THUMBS_PER_HALF + col)
            }
            _ => None,
        }
    }

    /// The half-local matrix coordinate `(half, row, col)` of a logical key
    /// position, or `None` if `key_index` is not below
    /// [`CorneMatrixMap::KEY_COUNT`]. Inverse of
    /// [`CorneMatrixMap::key_index`].
    pub const fn matrix_position(key_index: u8) -> Option<(SplitHalf, u8, u8)> {
        if key_index >= Self::KEY_COUNT {
            return None;
        }
        let cols = Self::COLS as u8;
        if key_index < Self::FIRST_THUMB {
            let row = key_index / (2 * cols);
            let col = key_index % (2 * cols);
            return Some(if col < cols {
                (SplitHalf::Left, row, col)
            } else {
                (SplitHalf::Right, row, col - cols)
            });
        }
        let thumb = key_index - Self::FIRST_THUMB;
        Some(if thumb < Self::THUMBS_PER_HALF {
            (
                SplitHalf::Left,
                Self::THUMB_ROW,
                cols - Self::THUMBS_PER_HALF + thumb,
            )
        } else {
            (
                SplitHalf::Right,
                Self::THUMB_ROW,
                thumb - Self::THUMBS_PER_HALF,
            )
        })
    }

    /// The half a logical key position is on, or `None` if `key_index` is
    /// not below [`CorneMatrixMap::KEY_COUNT`].
    pub const fn half_of(key_index: u8) -> Option<SplitHalf> {
        match Self::matrix_position(key_index) {
            Some((half, _, _)) => Some(half),
            None => None,
        }
    }

    /// Bit mask of the logical key positions on `half` that are held in a
    /// split batch's `pressed_mask` (see [`pressed_bit`]).
    pub fn held_keys(half: SplitHalf, pressed_mask: u32) -> u64 {
        (0..Self::KEY_COUNT)
            .filter(|key| match Self::matrix_position(*key) {
                Some((on, row, col)) => on == half && pressed_mask & pressed_bit(row, col) != 0,
                None => false,
            })
            .fold(0, |mask, key| mask | 1 << key)
    }

    /// The switches that send a satellite half to its UF2 bootloader when they
    /// are held alone while it has no central: the outer key of the top row
    /// and all three thumb keys. In the format of a batch's `pressed_mask`.
    pub const fn recovery_chord(half: SplitHalf) -> u32 {
        let (outer, thumb) = match half {
            SplitHalf::Left => (0, 3),
            SplitHalf::Right => (5, 0),
        };
        pressed_bit(0, outer)
            | pressed_bit(Self::THUMB_ROW, thumb)
            | pressed_bit(Self::THUMB_ROW, thumb + 1)
            | pressed_bit(Self::THUMB_ROW, thumb + 2)
    }

    /// Bit mask of every logical key position on `half`, in the format of
    /// [`HoldTapProfile::hold_trigger_mask`].
    pub const fn half_mask(half: SplitHalf) -> u64 {
        let mut mask = 0u64;
        let mut key_index = 0;
        while key_index < Self::KEY_COUNT {
            let on_half = matches!(
                (Self::half_of(key_index), half),
                (Some(SplitHalf::Left), SplitHalf::Left)
                    | (Some(SplitHalf::Right), SplitHalf::Right)
            );
            if on_half {
                mask |= 1 << key_index;
            }
            key_index += 1;
        }
        mask
    }
}

/// Index of the factory base layer (`def` in `corne.keymap`).
pub const LAYER_BASE: u8 = 0;

/// Index of the factory navigation layer (`nav`, display name "Lower").
pub const LAYER_NAV: u8 = 1;

/// Index of the factory number layer (`num`, display name "Raise").
pub const LAYER_NUM: u8 = 2;

/// Index of the factory system layer: hold the [`LAYER_NAV`] or [`LAYER_NUM`]
/// key, then the other one. It stays active until the second key is released.
pub const LAYER_SYSTEM: u8 = 3;

/// Hold-tap profile slot of `hml`, the left-hand home-row mod.
pub const HML_PROFILE_ID: u8 = 0;

/// Hold-tap profile slot of `hmr`, the right-hand home-row mod.
pub const HMR_PROFILE_ID: u8 = 1;

/// `hold-trigger-key-positions` of `hml`: every right-half position
/// (`6..=11`, `18..=23`, `30..=35`, `39..=41`).
pub const HML_HOLD_TRIGGER_MASK: u64 = 0x0000_038f_c0fc_0fc0;

/// `hold-trigger-key-positions` of `hmr`: every left-half position
/// (`0..=5`, `12..=17`, `24..=29`, `36..=38`).
pub const HMR_HOLD_TRIGGER_MASK: u64 = 0x0000_0070_3f03_f03f;

/// Timing and flavor shared by `hml` and `hmr`.
const fn home_row_mod(id: u8, hold_trigger_mask: u64) -> HoldTapProfile {
    HoldTapProfile {
        id,
        flavor: HoldTapFlavor::Balanced,
        tapping_term_ms: 280,
        quick_tap_ms: 175,
        require_prior_idle_ms: 150,
        hold_trigger_on_release: true,
        hold_trigger_mask,
    }
}

/// The `hml` profile: balanced, 280 ms tapping term, 175 ms quick tap, 150 ms
/// prior idle, holds only for right-hand keys.
pub const HML_PROFILE: HoldTapProfile = home_row_mod(HML_PROFILE_ID, HML_HOLD_TRIGGER_MASK);

/// The `hmr` profile: as [`HML_PROFILE`], holds only for left-hand keys.
pub const HMR_PROFILE: HoldTapProfile = home_row_mod(HMR_PROFILE_ID, HMR_HOLD_TRIGGER_MASK);

/// Profile stored in the slots the factory layout leaves unused: the ZMK
/// hold-tap defaults (hold-preferred, 200 ms, no quick tap, no prior idle, no
/// positional rule).
pub const fn unused_hold_tap_profile(id: u8) -> HoldTapProfile {
    HoldTapProfile {
        id,
        flavor: HoldTapFlavor::HoldPreferred,
        tapping_term_ms: 200,
        quick_tap_ms: 0,
        require_prior_idle_ms: 0,
        hold_trigger_on_release: false,
        hold_trigger_mask: 0,
    }
}

const KEYS: usize = CorneMatrixMap::KEY_COUNT as usize;

/// `&kp CODE`.
const fn kp(code: KeyCode) -> Action {
    Action::key(code)
}

/// `&kp LS(CODE)`.
const fn ls(code: KeyCode) -> Action {
    Action::key_with_mods(code, Modifiers::LSHIFT)
}

/// `&trans`.
const TRANS: Action = Action::Transparent;

/// `&bt BT_SEL n`.
const fn bt(profile: u8) -> Action {
    Action::BtSelect(profile)
}

/// `&mo n`.
const fn mo(layer: u8) -> Action {
    Action::MomentaryLayer(layer)
}

/// Reboots `component` into its UF2 bootloader.
const fn boot(component: Component) -> Action {
    Action::BootloaderOn(component)
}

/// `&hml LEFT_GUI F`.
const HML_F: Action = Action::hold_tap(HML_PROFILE_ID, KeyCode::LGUI, KeyCode::F);

/// `&hmr LEFT_GUI J`.
const HMR_J: Action = Action::hold_tap(HMR_PROFILE_ID, KeyCode::LGUI, KeyCode::J);

type K = KeyCode;

/// Factory base layer.
#[rustfmt::skip]
pub const BASE_LAYER: [Action; KEYS] = [
    kp(K::ESC),    kp(K::Q), kp(K::W), kp(K::E),    kp(K::R),  kp(K::T),         kp(K::Y),         kp(K::U),  kp(K::I),     kp(K::O),   kp(K::P),    kp(K::BACKSLASH),
    kp(K::LSHIFT), kp(K::A), kp(K::S), kp(K::D),    HML_F,     kp(K::G),         kp(K::H),         HMR_J,     kp(K::K),     kp(K::L),   kp(K::SEMI), kp(K::SINGLE_QUOTE),
    kp(K::LCTRL),  kp(K::Z), kp(K::X), kp(K::C),    kp(K::V),  kp(K::B),         kp(K::N),         kp(K::M),  kp(K::COMMA), kp(K::DOT), kp(K::FSLH), kp(K::ENTER),
                                       kp(K::LALT), mo(LAYER_NUM), kp(K::SPACE), kp(K::BACKSPACE), mo(LAYER_NAV), kp(K::TAB),
];

/// Factory navigation layer.
#[rustfmt::skip]
pub const NAV_LAYER: [Action; KEYS] = [
    kp(K::GRAVE), kp(K::F1), kp(K::F2), kp(K::F3), kp(K::F10), bt(0),         TRANS,           kp(K::MINUS), kp(K::EQUAL), TRANS,                 TRANS,                  TRANS,
    TRANS,        kp(K::F4), kp(K::F5), kp(K::F6), kp(K::F11), bt(1),         TRANS,           kp(K::LEFT),  kp(K::DOWN),  kp(K::UP),             kp(K::RIGHT),           TRANS,
    TRANS,        kp(K::F7), kp(K::F8), kp(K::F9), kp(K::F12), bt(2),         TRANS,           ls(K::N9),    ls(K::N0),    kp(K::LEFT_BRACKET),   kp(K::RIGHT_BRACKET),   kp(K::C_PLAY_PAUSE),
                                        TRANS,     mo(LAYER_SYSTEM), TRANS,   TRANS,           TRANS,        TRANS,
];

/// Factory number layer.
#[rustfmt::skip]
pub const NUM_LAYER: [Action; KEYS] = [
    kp(K::TAB), kp(K::N1), kp(K::N2), kp(K::N3), kp(K::N0), TRANS,         TRANS,      TRANS, TRANS, TRANS, TRANS, TRANS,
    TRANS,      kp(K::N4), kp(K::N5), kp(K::N6), TRANS,     TRANS,         TRANS,      TRANS, TRANS, TRANS, TRANS, TRANS,
    TRANS,      kp(K::N7), kp(K::N8), kp(K::N9), TRANS,     TRANS,         TRANS,      TRANS, TRANS, TRANS, TRANS, TRANS,
                                      TRANS,     TRANS,     TRANS,         kp(K::DEL), mo(LAYER_SYSTEM), TRANS,
];

/// Factory system layer.
#[rustfmt::skip]
pub const SYSTEM_LAYER: [Action; KEYS] = [
    TRANS, TRANS, TRANS, TRANS, TRANS, TRANS,         Action::BtClear, TRANS, TRANS, TRANS, TRANS, boot(Component::Dongle),
    TRANS, TRANS, TRANS, TRANS, TRANS, TRANS,         TRANS,           TRANS, TRANS, TRANS, TRANS, boot(Component::Left),
    TRANS, TRANS, TRANS, TRANS, TRANS, TRANS,         TRANS,           TRANS, TRANS, TRANS, TRANS, boot(Component::Right),
                         TRANS, TRANS, TRANS,         TRANS,           TRANS, TRANS,
];

/// A layer whose 42 positions all fall through to the layer below.
pub const TRANSPARENT_LAYER: [Action; KEYS] = [TRANS; KEYS];

/// Widens a 42-key Corne layer to a full [`MAX_KEYS`] row; the positions the
/// board does not have stay [`Action::NoOp`].
pub const fn widen_layer(layer: &[Action; KEYS]) -> [Action; MAX_KEYS] {
    let mut wide = [Action::NoOp; MAX_KEYS];
    let mut key_index = 0;
    while key_index < KEYS {
        wide[key_index] = layer[key_index];
        key_index += 1;
    }
    wide
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_zero_to_two_are_row_major_across_both_halves() {
        for row in 0..3u8 {
            for col in 0..6u8 {
                assert_eq!(
                    CorneMatrixMap::key_index(SplitHalf::Left, row, col),
                    Some(row * 12 + col)
                );
                assert_eq!(
                    CorneMatrixMap::key_index(SplitHalf::Right, row, col),
                    Some(row * 12 + 6 + col)
                );
            }
        }
    }

    #[test]
    fn held_keys_reads_one_half_of_a_pressed_mask() {
        let mask = pressed_bit(0, 1) | pressed_bit(3, 0);
        assert_eq!(
            CorneMatrixMap::held_keys(SplitHalf::Right, mask),
            1 << 7 | 1 << 39
        );
        assert_eq!(CorneMatrixMap::held_keys(SplitHalf::Left, mask), 1 << 1);
    }

    #[test]
    fn thumb_row_has_three_keys_per_half() {
        let left: [Option<u8>; 6] =
            core::array::from_fn(|col| CorneMatrixMap::key_index(SplitHalf::Left, 3, col as u8));
        assert_eq!(left, [None, None, None, Some(36), Some(37), Some(38)]);

        let right: [Option<u8>; 6] =
            core::array::from_fn(|col| CorneMatrixMap::key_index(SplitHalf::Right, 3, col as u8));
        assert_eq!(right, [Some(39), Some(40), Some(41), None, None, None]);
    }

    #[test]
    fn out_of_range_coordinates_have_no_key() {
        for half in [SplitHalf::Left, SplitHalf::Right] {
            assert_eq!(CorneMatrixMap::key_index(half, 4, 0), None);
            assert_eq!(CorneMatrixMap::key_index(half, 0, 6), None);
            assert_eq!(CorneMatrixMap::key_index(half, u8::MAX, u8::MAX), None);
        }
    }

    #[test]
    fn every_position_maps_to_exactly_one_coordinate() {
        let mut seen = [false; KEYS];
        for half in [SplitHalf::Left, SplitHalf::Right] {
            for row in 0..4u8 {
                for col in 0..6u8 {
                    let Some(key_index) = CorneMatrixMap::key_index(half, row, col) else {
                        continue;
                    };
                    assert!(
                        !seen[key_index as usize],
                        "position {key_index} mapped twice"
                    );
                    seen[key_index as usize] = true;
                    assert_eq!(
                        CorneMatrixMap::matrix_position(key_index),
                        Some((half, row, col))
                    );
                    assert_eq!(CorneMatrixMap::half_of(key_index), Some(half));
                }
            }
        }
        assert!(seen.iter().all(|mapped| *mapped));
        assert_eq!(CorneMatrixMap::matrix_position(42), None);
        assert_eq!(CorneMatrixMap::half_of(u8::MAX), None);
    }

    #[test]
    fn hold_trigger_masks_are_the_opposite_half() {
        assert_eq!(
            CorneMatrixMap::half_mask(SplitHalf::Right),
            HML_HOLD_TRIGGER_MASK
        );
        assert_eq!(
            CorneMatrixMap::half_mask(SplitHalf::Left),
            HMR_HOLD_TRIGGER_MASK
        );
        assert_eq!(HML_HOLD_TRIGGER_MASK & HMR_HOLD_TRIGGER_MASK, 0);
        assert_eq!(
            HML_HOLD_TRIGGER_MASK | HMR_HOLD_TRIGGER_MASK,
            (1u64 << CorneMatrixMap::KEY_COUNT) - 1
        );
    }

    #[test]
    fn hold_trigger_masks_match_the_zmk_position_lists() {
        // `hold-trigger-key-positions` of `hml` and `hmr`, verbatim from
        // `corne.keymap`. Positions 42 and above do not exist on a Corne.
        let hml = [
            50, 51, 52, 53, 54, 55, 56, 57, 43, 6, 18, 30, 44, 7, 9, 10, 11, 19, 20, 21, 22, 23,
            31, 32, 33, 34, 35, 45, 46, 47, 48, 49, 8, 39, 40, 41,
        ];
        let hmr = [
            0, 1, 2, 3, 4, 5, 12, 13, 14, 15, 16, 17, 24, 25, 26, 27, 28, 29, 36, 37, 38, 42, 50,
            51, 52, 53, 54, 55, 56, 57,
        ];
        let mask_of = |positions: &[u8]| {
            positions
                .iter()
                .filter(|position| **position < CorneMatrixMap::KEY_COUNT)
                .fold(0u64, |mask, position| mask | 1 << position)
        };
        assert_eq!(mask_of(&hml), HML_HOLD_TRIGGER_MASK);
        assert_eq!(mask_of(&hmr), HMR_HOLD_TRIGGER_MASK);
    }

    #[test]
    fn home_row_mod_profiles_match_the_zmk_behaviors() {
        for (profile, id, mask) in [
            (HML_PROFILE, 0, 0x0000_038f_c0fc_0fc0),
            (HMR_PROFILE, 1, 0x0000_0070_3f03_f03f),
        ] {
            assert_eq!(profile.id, id);
            assert_eq!(profile.flavor, HoldTapFlavor::Balanced);
            assert_eq!(profile.tapping_term_ms, 280);
            assert_eq!(profile.quick_tap_ms, 175);
            assert_eq!(profile.require_prior_idle_ms, 150);
            assert!(profile.hold_trigger_on_release);
            assert_eq!(profile.hold_trigger_mask, mask);
        }
    }

    #[test]
    fn the_recovery_chord_is_the_outer_top_key_and_the_thumbs() {
        for (half, keys) in [
            (SplitHalf::Left, [0, 36, 37, 38]),
            (SplitHalf::Right, [11, 39, 40, 41]),
        ] {
            let chord = CorneMatrixMap::recovery_chord(half);
            // Four switches, each with a key on this half.
            assert_eq!(chord.count_ones(), 4);
            let want = keys.iter().fold(0u64, |mask, key| mask | 1 << key);
            assert_eq!(CorneMatrixMap::held_keys(half, chord), want);
        }
    }

    #[test]
    fn widened_layers_pad_with_no_op() {
        let wide = widen_layer(&TRANSPARENT_LAYER);
        assert!(wide[..KEYS].iter().all(|a| *a == Action::Transparent));
        assert!(wide[KEYS..].iter().all(|a| *a == Action::NoOp));
    }
}
